# Step Output — Phase: phase-4, part A (P4.1 e2e-variant plumbing) (PRD `docs/prd-update-keeps-sessions.md`)

> Append-only. Each implementation/fix round is added as a new `## Retry N` block. Do not delete earlier retries.
> Created by Claude · Classification: INTERNAL

---

## Retry 0 (part A: P4.1, decision D17)

**Date:** 2026-12-08
**Subagent:** implementer (model claude-opus-5-5)
**Base:** 26eb855. Binding plan: `docs/prd-verify/phase-4-plan.md` part A + orchestrator rulings.
**Not in this part:** signed scenarios (part C), AC40 / corpus tests (part B), docs (part D), the explicit login-keychain path (see open issues).

### Status

Done for part A. One compile-time switch selects the namespace: cargo feature `e2e` (muya-peer, muya-core, muyad,
muya-ptyd, muyactl; muya-switchover's existing one) and Swift `-D MUYA_E2E`. No runtime selector exists; the
production build carries no e2e id, path or guard text (checked with `strings` on every Mach-O of the bundle), and
the e2e build carries none of the seven production ids AC44(a) lists. An unsigned e2e bundle was built once; no
launchd job was bootstrapped.

### What changed

| File | Change |
|---|---|
| `crates/muya-peer` | feature `e2e`: peer ids `com.staunch.muya.e2e[.native\|.ptyd\|.muyad\|.mcp\|.muyactl]` (whole literals); `socket_dir()` returns an error (no default socket, no temp-dir fallback); `passwd_home()` (`getpwuid_r`), `real_home_refusal()` (equality after `canonicalize`, never a prefix; unset / empty / relative HOME and an unreadable passwd entry are refused), `refuse_real_home(program)` → exit 78. Two tests. |
| `crates/muyad/src/main.rs`, `build.rs` | guard is the first statement of `main` (before `--return-classic` and the MCP-helper refresh); e2e accepts switchover ids only inside its own namespace; build.rs embeds an `__info_plist` with the e2e identifier under `e2e`. |
| `crates/muya-ptyd/src/main.rs`, `build.rs` | guard before every mode except `--exec-with-ctty` (creates nothing, runs with the session's HOME); e2e `__info_plist`. |
| `crates/muyactl` | feature `e2e`, guard first. |
| `crates/muya-core` | feature `e2e`: Keychain services `…e2e.vault`, `…e2e.scrollback`; scheduler label / plist `…e2e.scheduler`; `bg_service::PLIST` now reuses `schedules::SCHEDULER_AGENT_PLIST`. |
| `crates/muya-switchover` | under `e2e`: `SERVICE_LABELS` / `CLASSIC_SCHEDULER_LABEL` are the e2e labels, and `ids()` without the env override returns the e2e app ids (before: production ids). |
| `app/Sources/Logic/Namespace.swift` (new) | `MuyaNamespace`: labels, plist names, app socket path (`<home>/run/muyad.sock` in e2e), `refusesHome` (same rule as Rust). |
| `V5Logic.swift`, `TakeoverPolicy.swift`, `ServiceRecovery.swift`, `Onboarding.swift`, `RestartDialog.swift` | every hard-coded `com.staunch.muya.{muyad,ptyd,scheduler}` label / plist now comes from `MuyaNamespace`. |
| `app/Sources/App/main.swift`, `Services.swift` | e2e guard before AppKit starts; e2e `LoginItem.isRealHome` = "not the passwd home" (D17's one real-home check, inverted so the e2e app manages its own jobs on the redirected root). |
| `app/build.sh` | `MUYA_E2E=1` → `build-e2e/` (`MUYA_E2E_HOOKS=1` → `build-e2e-hooks/`), id `com.staunch.muya.e2e`, strings checks both ways. Release build: new gate against e2e strings. |
| `scripts/bundle.sh` | `MUYA_E2E_ID` must equal `com.staunch.muya.e2e`; output `target-release-e2e/bundle/<flavor>[-hooks]`; state root `MUYA_E2E_HOME` (default `<passwd home>/Library/Application Support/MuyaE2E/home`), refused if it is the real home; 103-byte check for `run/{muyad,ptyd,muyad-broker}.sock` and `.claude/muya-ssh-broker.sock`; generated plists `com.staunch.muya.e2e.{muyad,ptyd}.plist` with `EnvironmentVariables.HOME` and explicit `--socket` / `--ptyd`; strings gates in both directions. |
| `scripts/bundle.sh` (e2e only, cont.) | the bundled notifier's `CFBundleIdentifier` becomes `com.staunch.muya.e2e.notifier` (muyad finds it by path); the muyad plist also sets `MUYA_SWITCHOVER_PASS_ENV=1`, so the existing `open --env HOME=…` pass-through (`muya-switchover/src/sysplatform.rs` `launch`, `V5Startup` relaunch) gives the relaunched app the state root instead of the real home it would refuse. |
| `scripts/sign.sh` | signing identifiers follow the bundle id's namespace (`com.staunch.muya.e2e.*` for an e2e bundle). |
| `app/Tests/NamespaceTests.swift` (new), `Tests/main.swift`, `app/.gitignore` | two Swift tests; new build dirs ignored. |

### Latent bug found and fixed

`bundle.sh` built the e2e daemons with `cargo build -p muya-ptyd -p muyad -p muyactl --features muyad/e2e`. muyad and
muya-ptyd have a self dev-dependency of the same name, so `muyad/e2e` is read as "feature `e2e` of the dependency
`muyad`" and silently dropped (`rustc` got no `--cfg feature="e2e"` for muyad / muya-ptyd; only muyactl, which has no
self dependency, got it). The e2e daemons were therefore production daemons. Now one cargo run per package with a
plain `--features`, and the bundle gate fails if a daemon lacks the e2e namespace or the guard.

### Tests and evidence

| Check | Result |
|---|---|
| `cargo test --workspace --no-fail-fast` | 927 passed, 0 failed (exit 0). A first run under load (load avg 5-9) failed 7 muya-ptyd handoff / ptyd tests with "no answer within 2s"; `cargo test -p muya-ptyd` alone and the full rerun were green (ruling 2 flakes, not touched by this part) |
| `cargo test -p muya-peer --features e2e` | 10 passed (e2e id test, guard test) |
| `bash app/build.sh test` | 446 tests, 0 failures |
| Negative controls | guard compared without `canonicalize` → Rust test FAILS; guard as a prefix rule → Rust test FAILS (state root refused); Swift `refusesHome` without normalisation → 2 Swift checks FAIL. All reverted |
| `SCENARIOS=main bash app/verify-update-keeps-sessions.sh` | 20 PASS, exit 0 on the last two runs. Intermittent: the first two runs of this build failed only `resize delivered` ([14 98] → [14 98]); the base-26eb855 app passed in between and this build passed twice after. Cause not established (load was not lower on the passing runs); this part changes no resize or window code |
| e2e test-hooks bundle (`MUYA_E2E_HOOKS=1`) | built once: muyad, muya-ptyd and MuyaNative carry the guard and `MUYA_TEST_` strings, no production id; output `target-release-e2e/bundle/release-hooks/` |
| Production bundle (`bundle.sh`, unsigned) | `check-no-test-hooks: 7 binaries clean`; 0 hits for `com.staunch.muya.e2e\|MuyaE2E\|test build refuses\|MUYA_E2E` in all 7 binaries; LaunchAgents unchanged; ad-hoc `sign.sh` gives production identifiers |
| e2e bundle (`MUYA_E2E_ID=com.staunch.muya.e2e bundle.sh`, unsigned) | 0 production ids (AC44(a) list) in all 7 binaries and both plists; embedded `__info_plist` says `com.staunch.muya.e2e.ptyd` / `.muyad`; plists carry `HOME` and explicit sockets; ad-hoc `sign.sh` gives `com.staunch.muya.e2e.*` identifiers |
| Guard, real HOME (non-bundle e2e binaries) | muyad, muya-ptyd (plain, `--handoff-probe`, `--resume-handoff`), muyactl, MuyaNative: exit 78; HOME unset or `$HOME/` also 78; no file in the scratch dir; production socket dir listing and the dev/inode of both sockets and the home listing identical before and after |
| e2e on a redirected root | without `--socket` muyad / ptyd exit 1 ("no default socket directory"); with `--socket` the e2e ptyd binds |

### Self-review (org rule 6)

| # | Severity | Finding | State |
|---|---|---|---|
| 1 | High | `--features muyad/e2e` dropped silently: the e2e daemons had production ids and labels | fixed (above) |
| 2 | Medium | e2e `v5::ids()` fell back to production app ids when the env override was unset, and e2e muyad accepted them | fixed |
| 3 | Medium | D17 "login keychain opened by explicit path" not implemented: with HOME redirected the e2e daemons use the default search list | open, for part C / AC50 (ruling 1: throwaway file keychain) |
| 4 | Low | the e2e app registers its own e2e agents (and the login item if that preference is on) on any non-real HOME | open by design; part C must unregister and boot out `com.staunch.muya.e2e.*` |
| 5 | Low | the old `e2e-self-update.sh` scenarios sign the e2e muyad as `com.staunch.muya.muyad` and rely on its default socket; they no longer work | open, part C rewrites the script |
| 6 | Medium | the update relaunch of an e2e app through `open` would get the real home and exit 78 | fixed (`MUYA_SWITCHOVER_PASS_ENV` in the e2e muyad plist) |
| 7 | Low | the e2e bundle's notifier kept the production bundle id `com.staunch.muya.notifier` | fixed |
| 8 | Low | the guard is in muyad, muya-ptyd, muyactl and MuyaNative only; `muya-ssh-mcp` (classic crate), the `muya` launcher (execs MuyaNative, which refuses) and `MuyaNotifier` have none. AC44(e) says "each … helper binary" | open, part C decides (scope: the sidecar lives in `src-tauri`) |

Security-Review: done (Claude) - 8 findings, 4 fixed

Note for part B: existing tests that assert production literals (e.g. `V5Tests`, `launchd.rs`, `v5.rs`) fail when run with
`--features e2e` or `MUYA_E2E=1 build.sh test`; only the default configurations are meant to pass.

### For part C

- Build: from `native/`, with the env of `CLAUDE.md`: `MUYA_E2E_ID=com.staunch.muya.e2e [MUYA_E2E_HOOKS=1] [MUYA_E2E_HOME=<abs>] bash scripts/bundle.sh` → `target-release-e2e/bundle/release[-hooks]/Muya.app`.
- Sign a copy inside the run's work dir: `MUYA_SIGN_IDENTITY=<sha-1 of the Developer ID identity> bash scripts/sign.sh <copy>/Muya.app`.
- Before the app registers the agents: `mkdir -m 700 -p "<E2E_HOME>/run"` (the daemons bind there and do not create it).
- Start the app: `open -n --env HOME="<E2E_HOME>" --env MUYA_SWITCHOVER_PASS_ENV=1 <copy>/Muya.app` (it exits 78 on the real home); it registers `com.staunch.muya.e2e.{muyad,ptyd}.plist`. Cleanup: unregister / `launchctl bootout gui/$(id -u)/com.staunch.muya.e2e.{muyad,ptyd}`, then remove the state root.
- AC51: apply the same hunks to a v5.0.12 worktree (muya-peer, muya-core constants, switchover labels / ids, muyad and muya-ptyd main + build.rs, the Swift namespace and guard, bundle.sh / build.sh / sign.sh).
