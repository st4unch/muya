# Step output — Phase 4 part D (P4.4 docs, AC41, AC58 unsigned)

## Retry 0

Base: 26eb855. Model: claude-opus-5-5. Scope: docs, CHANGELOG, header comment of `native/scripts/e2e-self-update.sh`. No code changed.

### Changes

| File | Change |
|---|---|
| `docs/native/fallbacks.md` | S8: one-line pointer to `docs/prd-update-keeps-sessions.md` |
| `docs/prd-native-rewrite.md` | one-line pointer under AC19 (D30 dialog) and under AC23 (D8 encrypted scrollback) |
| `docs/native/release.md` | new section "Runbook: updates that keep sessions": state files, reading `upgrade.status` / `restore.status`, forcing the restore path, clearing the failed-handoff latch, recovering a damaged registry, recovering the scrollback key, the signed e2e run |
| `CHANGELOG.md` | `[Unreleased]` → `### Changed`: the AS13 line, written for users |
| `native/scripts/e2e-self-update.sh` | header: the real `~/.Trash` note already existed; added that only the copy the run installed goes there and that the run does not empty the Trash |

### AC41

```
docs/native/fallbacks.md: 1     (grep -c 'prd-update-keeps-sessions')
docs/prd-native-rewrite.md: 2
docs/SYSTEM.md: 1               (grep -c 'Muya 5 native: daemons, update and session lifecycle')
```
PASS.

### AC58 (unsigned half, on 26eb855 — re-run on the merged Phase 4 candidate after parts A and C land)

`MUYA_FLAVOR=release bash native/scripts/bundle.sh` (the same call `release-v5.sh` makes before signing) → `native/target-release/bundle/release/Muya.app` (com.staunch.muya 5.0.12, ad-hoc, no Team ID). Then `bash native/scripts/check-no-test-hooks.sh native/target-release/bundle/release/Muya.app`:

```
check-no-test-hooks: 7 binaries clean
exit=0
```
`strings -a` counts of `MUYA_TEST_DISABLE_|MUYA_TEST_HANDOFF_|MUYA_TEST_NO_SCROLLBACK_KEY`: muyad 0, muya-ptyd 0, MuyaNative 0. PASS (unsigned). The signed/notarized `release-v5.sh` run is not done here (part C / operator).

### Runbook facts checked against the code

- RPC names and fields: `crates/muyad/src/rpc.rs` (`upgrade.status`, app-only gate for `sessions.*` / `restore.*`), `lib.rs` `upgrade_status()` (`ptyd_unverified`, `ptyd_deferred`, `ptyd_deferred_reason`, `ptyd_replace_required`, `last_handoff_refused`, `handoff_in_progress`, `registry_unreadable`, `registry_stale`, plus `ptyd_linked` added by the rpc), deferred reasons from `lib.rs` `defer(...)` calls.
- Latch: `handoff.rs` (`handoff-attempts.json`, `attempts[]` + `deaths[]`, missing file = empty latch, re-read on every check). The PRD §7 field names (`pairs`, `idle_replaced`) and the "pruned at each start" rule for pairs are not what the code does; the runbook documents the code. Only deaths are pruned (`prune_deaths`), attempts are capped at 64 records.
- Registry: `registry.rs` (`.corrupt-<ms>` move-aside, higher schema untouched, unknown held uuids re-entered as shell entries); GC: `scrollback_host.rs` `gc_orphans`.
- Scrollback key: `muya-core/src/scrollback.rs` (Keychain service/account, `scrollback.key`, counter rule), retries in `scrollback_host.rs`.
- No shipped CLI calls `upgrade.status` (`muyactl` = status/sessions/doctor/secret); the runbook says so and uses the test-hooks debug socket (`ac-upgrade-status`, `ac-rpc`, `state restore`) for dev stacks.
- muyad's LaunchAgent plist has no `StandardErrorPath` and no other log sink was found (`dup2`/`os_log`/`Library/Logs` grep), so the runbook states that release-build stderr is not kept.
- `restore.begin` is only called by the app (`RestoreState.swift`), so the runbook says a restore needs a connected app; a forced ptyd kill counts as a death (`counts_as_death`); `ptyd_replace_required` is never automatic (`handoff_policy.rs`); an unreadable latch also blocks idle replacement (`lib.rs` idle branch); muyad restart is documented as `launchctl kill SIGTERM` (the `SIGTERM` handler records `teardown_at`).

### Notes for the orchestrator

- `docs/SYSTEM.md` §15.6 still says the handoff/restore work is "not built"; out of this part's scope, not changed.
- The D17 e2e scenarios are documented as "added by Phase 4 part C"; release.md should list their flags once part C lands.
- No signing, no Keychain access, no production daemon touched.

Security-Review: done (Claude) - 0 findings, 0 fixed (docs and a comment only; no committed secrets, home paths or PII).
