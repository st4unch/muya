# Step output: P2-daemon-rpc

MODEL: claude-sonnet-5-5

## Retry 0

### Changed files
- `native/crates/muyad/src/inventory_host.rs` (new): scan thread, cache file, the two methods' logic, test seams (`Gate`, `Stats`, `wait_idle`, `crash_before_rename`; all `cfg(any(test, feature = "test-hooks"))`).
- `native/crates/muyad/src/rpc.rs`: field `inventory`, `with_inventory`, and a thin `call_as` wrapper (app-only check, dispatch, `workspace.set_roots` observer); the previous body is unchanged and now named `call_routed`. The `"workspace.set_roots"` arm is byte-identical (AC32 awk diff empty).
- `native/crates/muyad/src/lib.rs`: `pub mod inventory_host;`, getter `Muyad::state_dir()` (the directory only after `set_state_dir` accepted it).
- `native/crates/muyad/src/main.rs`: builds the host (`MUYA_TEST_NO_INVENTORY` skips it in a test-hooks build), event closure over a `Weak<Muyad>`, prefs path `prefs_path_in(HOME)`.
- `native/crates/muya-core/src/fs.rs`, `codex.rs`: D12 reduction; `list_mcps` on the bounded resolver (D21/D22). `inventory/tools.rs`: `run_bounded` split so its tail is `run_command(Command, deadline, cap, new_session)`; behaviour of `run_bounded` unchanged (P1 resolver tests still pass), `list_mcps` passes its own `command(bin)` so the binary's folder stays in front of PATH.
- Tests (new): `native/crates/muyad/tests/inventory_rpc.rs`, `inventory_proc.rs`, `inventory_cli_limits.rs`, `inventory_legacy.rs`, helpers `common/inv_fx.rs` (in-process fixtures) and `common/inv_proc.rs` (spawned-muyad harness: own HOME, PATH, SHELL, empty `MUYA_TEST_TOOL_CANDIDATES`).

### Commits
c3cd8c3 AC-19 + AC-40 (the two share `codex.rs`; one commit) · fcdd568 AC-14, 15, 16, 17, 18, 20, 21, 38, 43 (one shared host; the tests could not be split from it).

### Sanctioned edit of an existing test
`fs::tests::opencode_mcps_are_read_from_the_real_config_shape` now expects `/Users/someone/.pencil/mcp/out/mcp-server-darwin-arm64` (program token of the first array element) instead of the joined command line. PRD §4 bullet 1 / D12 require exactly this. No other existing test was changed.

### Per-AC result (each filter run alone: >=1 test, 0 failed)
| AC | Filter (`cargo test -p muyad ...`) | Tests run | Result |
|---|---|---|---|
| AC14 | inventory_rpc_cached | 1 | pass |
| AC15 | inventory_single_flight | 1 | pass |
| AC16 | inventory_cli_limits | 1 | pass (10 calls started and timed out, 4 skipped; at most 2 children alive) |
| AC17 | inventory_cache | 1 | pass |
| AC18 | inventory_access_and_off_switch | 1 | pass |
| AC19 | inventory_list_url_reduced | 1 | pass |
| AC20 | inventory_no_secret_in_log_or_cache | 1 | pass |
| AC21 | inventory_panic_isolated | 1 | pass |
| AC38 | inventory_roots_and_floor | 1 | pass |
| AC40 | inventory_legacy_list_bounded | 1 | pass |
| AC43 | inventory_generation_and_retry | 1 | pass |

Negative controls run: floor ignored -> AC38 fails (start gap 67 ms < 300 ms); refresh not coalescing -> AC15 fails (1 scan, not 2). A race found by AC18's control (the thread took a job one lock before marking `running`, so `wait_idle` could return early) was fixed: `running` is set in the same critical section that takes the job. All four test binaries were run 3 times in a row, no flake.

### Regression run
`cargo test --workspace --no-fail-fast` (from `native/`): 947 passed in the first run, 40 failed, all in four binaries (`handoff_daemon`, `handoff_idle`, `park`, `restore`). Cause is environmental and not this change (no Cargo manifest or lock differs from the base commit): their shared helper `common::hooked_ptyd` runs `cargo build --offline` after `common::fake_home()` has pointed HOME at a temp folder, so cargo finds no registry and reports "no matching package named `argon2`". With `CARGO_HOME=$HOME/.cargo RUSTUP_HOME=$HOME/.rustup` exported the same four binaries pass: park 5, handoff_idle 4, handoff_daemon 16, restore 18 (43 tests). `cargo test -p muya-core`: 578 passed, 0 failed, 17 ignored (unchanged from P1). Every new muyad filter ran alone and green (table above).

### Decisions
1. Reply state is computed from what was served before the call's own revalidation request. So the very first call on a daemon with no cache answers `never` and starts the scan; a call during the scan answers `scanning`; this makes AC17's "corrupt or newer cache gives `never`" literally observable.
2. Host lives on `Rpc` (`with_inventory`), not on `Muyad`. The app-only check and the roots observer are in `call_as` next to the other app-only methods; behaviour equals dispatch through the Muyad handle. Without a host (no-inventory build or old daemon) the two names fall through to `unknown method '<name>'` for any caller.
3. `workspace.set_roots` observer: `call_as` wrapper marks roots known only after `Ok`; it starts no scan. Roots come from `load_workspace_roots` in production; tests inject a provider (the roots store is a process-global static, so only AC38 pushes through the real method).
4. Floor: window starts at the start of the last scan (manual ones included); requests inside it, or during a running scan, coalesce into one trailing revalidation at `last_start + floor`. A Refresh clears a pending revalidation request.
5. Refresh reply `started` is true when no scan was running or queued, false when the call joined one (one coalesced follow-up).
6. Cache: written by the scan thread only, via `scrollback::create_private_temp` (0600, O_NOFOLLOW, pid in the name) + fsync + rename; leftovers of dead writers are swept at start. Written only when sources were rescanned or the generation changed. A file with `version` greater than ours is never replaced (a newer muyad's data); a corrupt, older or oversize (>64 MiB) file is treated as no cache and replaced by the next scan.
7. Off switch is read from `prefs.json` on every call and again before every scan, so flipping it needs no restart; disabled reply is `{enabled:false, state:"never", ...empty}` and `inventory_refresh` fails `Disabled: resources inventory is off`.
8. Debug counters (`scans_started`, start times, last rescanned list) exist only in test / test-hooks builds, so release builds keep no growing vector.
9. `list_mcps`: the resolver is `Resolver::shared()` (its own memo). A manual inventory Refresh resets the scanner's resolver, not the shared one, so the legacy list's `absent` still expires on its own 60 s life. Recorded, does not block.
10. Not edited: `workspace.set_roots` arm, `workspace_roots.rs`, `local_guard.rs`, `rpc_git.rs`, broker ssh_scp guard, `usable()`, `bin_via_login_shell`, `command()`, Marketplace install/remove, `resources-state`, `verify-p7.sh`, `DebugP7.swift`, any Swift file. AC32 awk diffs for the four ranges and the file diffs are empty; `list_mcps` and `inventory/` contain no call of `usable()` or `bin_via_login_shell`.
11. Security review (org rule 6): `company-security-rules.md` is not present in this environment, so its checklist could not be run. Self-review of the diff: new reply paths are app-only; the cache file is 0600 and opened with O_NOFOLLOW; log lines are fixed strings (an io error kind at most); no config value reaches a reply, the cache or the log (AC20 spawns a real muyad with sentinels and reads its stderr and cache); children run in their own process group with exit detected before reaping. Security-Review: not run against the checklist (file absent) - 0 findings.

### Contract for P3
Methods (app-only, `Caller::Operator`; params `{}` are ignored):
- `resources.inventory` -> the snapshot, camelCase: `{version:1, enabled, state: "never"|"scanning"|"ready", refreshing, generation, scannedAt, roots[], tools[{tool, installed, version, lookup, path}], sources[{id, tool, path, root, status, code, scannedAt}], items[{id, tool, kind, name, origin, pluginId, root, state, rootStates{root: state}, stale, sourceId, sourcePath, transport, command, urlHost, event, matcher, handlerType, script, mcpServer, mcpTool, pluginScope, diagnostics[], file, description}], warnings[{code, path, source}]}`. Cache-only, never waits for a scan. Every call also asks for one revalidation (deferred by the 5 s floor, never dropped). With the off switch: `enabled:false, state:"never"`, everything else empty.
- `resources.inventory_refresh` -> `{generation: u64, started: bool}`; manual, not rate limited, single-flight with one follow-up. Error when off: `Disabled: resources inventory is off`.
- Errors (exact strings): `BadRequest: resources.inventory is app-only`, `BadRequest: resources.inventory_refresh is app-only`; daemon without the methods: `unknown method 'resources.inventory'` / `unknown method 'resources.inventory_refresh'` (also under `MUYA_TEST_NO_INVENTORY=1`).
- Event `resources.inventory_changed`, payload `{"generation": <u64>}`, sent exactly when the generation changes (first scan, every manual Refresh, changed content); the app reloads on every event and every reconnect. The event follows the served snapshot's update, so a reload then reads the new data.
- Prefs key `resourcesInventory` in `~/Library/Application Support/MuyaNative/prefs.json` (only explicit `false` disables). Cache `resources-inventory.json` in the muyad state directory.
- Test hooks for the live script (test-hooks builds only): `MUYA_TEST_NO_INVENTORY=1`, `MUYA_TEST_MANAGED_DIR`, `MUYA_TEST_TOOL_CANDIDATES` (read by `Config::from_env`).
- The first call after a muyad start without cache answers `state:"never"` (and starts the scan); treat `never` and `scanning` alike and wait for the event.
