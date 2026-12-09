# Step output: P3-app-live

MODEL: claude-sonnet-5-5

## Retry 0

### Changed files
- `native/app/Sources/Logic/InventoryLogic.swift` (new): models, filters, Compare, label table, mode / reload / row-source / detail decisions.
- `native/app/Tests/InventoryTests.swift` (new, registered in `Tests/main.swift`): `InventoryLogicTests` (9 tests).
- `native/app/Sources/Resources/ResourcesLogic.swift`: `ResourceTab.plugins` between MCPs and Marketplace.
- `native/app/Sources/Resources/ResourcesPage.swift`, `ResourcesService.swift`: second (inventory) model, Workspace picker, List/Compare, status line, Refresh, event/reconnect/focus reload, D25 detail. `reload()` and the legacy model are unchanged.
- `native/app/Sources/Resources/DebugInventory.swift` (new, test hooks): `ping`, `inv-state`, `inv-rows`, `inv-workspace`, `inv-view`, `inv-compare`, `inv-refresh`, `inv-focus`, `inv-dump`, `inv-detail`, `inv-raw`, `inv-raw-show`.
- `native/app/Sources/App/Debug.swift` (one dispatch line), `UI.swift` (post a connected notification), `build.sh` (new debug file on the app line).
- `native/app/make-inventory-fixtures.py`, `native/app/verify-resources-inventory.sh` (new).
- Not edited: `DebugP7.swift`, `verify-p7.sh`, guard files.

### Commits
2a93567 AC-22 · b53f179 AC-23, 24, 39 · bc1c55a AC-25..29 (the script is one file; steps landed in two commits).

### Per-AC evidence
| AC | Command | Result |
|---|---|---|
| AC22 | `cd native && bash app/build.sh test` | 469 tests, 0 failures (460 existing + 9 new) |
| AC23 | `bash native/app/verify-resources-inventory.sh rows` | exit 0; All counts 15/5/5/10/3, every row has tool, kind, origin, state |
| AC24 | `... workspace` | exit 0; R1 13/4/5/10/3, R2 13/4/5/7/3; Compare matrix equals section 3.1 (10 rows) |
| AC25 | `... responsive` | exit 0; 208 items, 20 pings pong, worst 1 ms, generation still old after the 20th, rows non-empty mid-scan |
| AC26 | `... secrets` | exit 0; every sentinel planted; 0 in inv-dump, raw replies, details, cache, muyad log, app log; esc/env rows symlink-escape, empty file+desc, kind=fields |
| AC27 | `... revalidate` | exit 0; generation 2 -> 3 within 10 s, p3 listed, unchanged after 3 focus commands 6 s apart |
| AC28 | `... fallback` | exit 0; both stacks mode=fallback, rows equal resources.list, Plugins hidden |
| AC29 | `... status` | exit 0; claude/codex installed with versions, opencode no; warnings exactly parse-error, wrong-type; managed rows only m1, ms; label "Not installed or no config found" |
| AC39 | `... legacy` | exit 0; resources-state counts equal list reply; no readme-only / legacyfiles rows; orphan.sh label correct |
| (all) | `bash native/app/verify-resources-inventory.sh` (full) | exit 0, 91 PASS, fails=0; manifest identical per step (AC32 manifest) |
| AC30 | `cargo test --workspace --no-fail-fast` (CARGO_HOME/RUSTUP_HOME + ghostty env) | 987 passed, 0 failed; Swift 469/0; p7.rs untouched |
| AC31 | verify-pages.sh exit 0 (96 PASS); verify-workspace-scope.sh exit 0 (34 PASS); `git diff 1c3856f` on verify-p7.sh and DebugP7.swift empty | verify-p7.sh exit 2: see below |
| AC32 | git diff 1c3856f on workspace_roots.rs, local_guard.rs, rpc_git.rs empty; the 4 awk ranges empty; `list_mcps` has no usable()/bin_via_login_shell call | pass |

### Pre-existing failure (AC31, verify-p7.sh)
verify-p7.sh fails 2 assertions ("create: claude got the skill-author wrapper", "create: request arrived verbatim"): the fake `claude` logs `$1`, which is `--permission-mode`. I built the app from `git archive 1c3856f` and ran the same script against the same daemons: identical 2 failures, exit 2. The failing code (`createCommand`) is untouched here, and the legacy assertions (skills=2, agents/hooks/mcps, file=, marketplace, plugin install, slash) all pass with the inventory page in place. AC31 "exit 0" cannot hold at BASE; not fixed because the script is protected.

### Decisions
- Negative control: making `applies` return true made the workspace step fail 6 assertions; reverted.
- Debug commands never wait for an RPC (they run on the main queue); `inv-raw` fires, `inv-raw-show` reads.
- `inv-rows` reads the rows the page rendered, in both modes.
- Reconnect reload through a notification posted from `UI.swift` (the page is lazy).
- Screenshots of list, file detail, fields detail and Compare checked in dark and light (via `snap`, not committed); Compare pane initially rendered blank (scroll document unsized), fixed.
- Security-Review: done (Claude) - 0 findings, 0 fixed (company-security-rules.md absent; self-review: app reads only the scanner-set `file`, no value fields exist, no new dependency).
