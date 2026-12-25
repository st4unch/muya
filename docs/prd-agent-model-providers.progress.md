---
status: done
prd: docs/prd-agent-model-providers.md
started: 2026-12-24
tier_acknowledged: config
max_retries_per_phase: 4
phases:
  phase-1:
    status: done
    checkpoint: "4945026"
    retries: 0
  phase-2:
    status: done
    checkpoint: "b2dc0a8"
    retries: 0
  phase-3:
    status: done
    checkpoint: "2299f1c"
    retries: 0
  phase-4:
    status: done
    checkpoint: "92892b3"
    retries: 0
---

## State
PRD v0.6 of 2026-12-24 on `feat/agent-model-providers`, base `09f0462` (Muya 5.0.26). The engine of all four phases is written; the page parts of Phase 3 and 4 are open.
Review round 1: 66/100, 8 P0. Round 2: 82/100, 4 P0. Round 3: 88/100, 1 P0. Round 4: 92/100, 1 P0.
Confirmation of round 4: APPROVE, 96/100, 0 P0, 0 P1, 1 P2 (adopted as AC-71). The review is done.
Phase 1 engine (AC-1 to AC-24, AC-49 to AC-57, AC-60 to AC-62, AC-64, AC-65, AC-69 to AC-71), Phase 2 Configuration area (AC-25 to AC-36,
AC-58, AC-59, AC-63, AC-66 to AC-68), Phase 3 import (AC-37 to AC-40), Phase 4 proposals (AC-41 to AC-46). Retired: 47, 48.

Phase 1 is done (2026-12-24). Engine of Phase 2 to 4 and the Configuration page are done; import sheet and proposal review follow, then the
full run and the review of the page code.

## Entry condition for Phase 1
The separate file-tool containment fix has landed on this branch, with its tests. Commit: `4945026`.

## Release gate
RG-1: not run
Early probe: not run

## Real-Pi and real-Claude tests
A phase closes only with the command and result line here. "0 tests run" is a failure.

| Phase | Criteria | Command | Result |
|---|---|---|---|
| 1 | AC-61, first run (Pi started by the test) | `cargo test -p muyad --features test-hooks --test model_providers_real -- --ignored --test-threads=1` | 2 passed, 0 failed (run twice, by the implementer and the orchestrator) |
| 1 | AC-13, AC-18, AC-51, AC-61 (through the manager), AC-70 | `cargo test -p muyad --features test-hooks --test model_providers_real -- --ignored --test-threads=1` | 8 passed, 0 failed |
| 1 | AC-65 | PRD §11.1, the two `--exact` commands | 1 passed; 1 passed |
| 1 | whole workspace and app, code of `eb3cdf0` | `cargo test --workspace --no-fail-fast`; `app/build.sh test`; `app/verify-background-agents.sh` | 1667 passed, 9 failed, 53 ignored; 582/0; 79/0 |
| 2 | AC-34, AC-59, AC-63 | PRD §11.1 | not run |

AC-61, socket and loopback comparison: every step passed in all three formats, so the transport of D2 stands. First text 1536 to 1650 ms before
the provider's last event, stop closed the provider's connection after 4 ms; loopback 1536 to 1644 ms and 3 to 6 ms. Without the socket
nothing reached the provider or the HTTP proxy. To repeat on the finished proxy.

## Checks on the document (v0.6)
`prd-lint` 0 P0, 0 P1. `cites` 18, 0 broken. `ac` 69 criteria, 0 not binary. Every criterion is in exactly one phase. The table of §7.7
was walked for all 108 combinations in v0.4: each had a row.

## Changes
| Date | File | What changed | AC |
|---|---|---|---|
| 2026-12-24 | `docs/prd-agent-model-providers.md` | v0.1 written | all |
| 2026-12-24 | `docs/SYSTEM.md` | §15.9 added: background agents, Pi's folder, the vault's separate maps | — |
| 2026-12-24 | `docs/prd-agent-model-providers.md` | v0.2 after round 1: socket instead of token and port, seals removed, custom default pins to Pi, lock option, environment rules, Claude sign-in fields, release gate | all |
| 2026-12-24 | `docs/prd-verify/agent-model-providers-p0-round-1.txt` | P0 list of round 1 | — |
| 2026-12-24 | `docs/prd-agent-model-providers.md` | v0.3 after round 2: transport in an own extension file, fallback removed, model order, Claude switch refused with project rules, `endAccess`, test rig, JSON examples | AC-62 to AC-68 new |
| 2026-12-24 | `docs/prd-verify/agent-model-providers-p0-round-2.txt` | P0 list of round 2 | — |
| 2026-12-24 | `docs/prd-agent-model-providers.md` | v0.4 after round 3: `lost` default, starts without a role, key needed for a new address, folder rule in the manager, stand-in Pi | AC-69, AC-70 new |
| 2026-12-24 | `docs/prd-verify/agent-model-providers-p0-round-3.txt` | P0 of round 3 | — |
| 2026-12-24 | `docs/prd-agent-model-providers.md` | v0.5 after round 4: key rule limited to existing vault entries, texts of rows 7, 9 and 11, answer headers in the stand-in log | AC-12, AC-22, AC-69 |
| 2026-12-24 | `docs/prd-verify/agent-model-providers-p0-round-4.txt` | P0 of round 4 | — |
| 2026-12-24 | `docs/prd-agent-model-providers.md` | v0.6, approved: rule for a locked vault covers every destination field, the key, header values and the lock option | AC-71 new |
| 2026-12-24 | `background/model_proxy.rs`, `background/pi/model_fetch.js` | Smallest socket listener and Pi's way to it | AC-61, part of AC-5 |
| 2026-12-24 | `muyad`: `model_provider_fixture.rs`, `tests/fixtures/pi_standin.mjs`, `tests/common/model_rig.rs`, `tests/model_providers*.rs` | Test rig of §11.1 | AC-61 |
| 2026-12-24 | `background/model_proxy.rs`, `gateway/downstream/remote.rs` (address and header rules shared), `muyad/tests/model_providers*.rs` | The finished proxy | AC-5 to AC-12, AC-14, AC-15, AC-55, proxy part of AC-1 and AC-56 |
| 2026-12-24 | `background/providers.rs`, `credstore.rs`, `gateway/audit.rs`, `muyad`: `rpc.rs`, `rpc_agents.rs`, `main.rs`, `tests/model_providers_rpc.rs`, `tests/fixtures/config-rpc/` | Records, vault map, app RPC, lock behaviour, audit | AC-3, AC-16, AC-17, AC-19, AC-56, AC-57, AC-71; without a real agent start: AC-1, AC-4, AC-54, AC-64, AC-69 |
| 2026-12-24 | `background/`: `manager.rs`, `pi.rs`, `pi_setup.rs`, `worker.rs`, `roles.rs`, `sandbox.rs`; `muyad`: `main.rs`, `tests/model_providers_{choose,run,real}.rs`, `tests/common/model_daemon.rs`; `app/verify-model-providers.sh` | Runs with a custom model, start rules, environment, folder rule, headless check | the rest of Phase 1 |

## Decisions
- Second independent security review (`4945026..eb3cdf0`): 0 Critical, 0 High, 0 Medium, 4 Low. The three repairs of the first review hold. The four
  are repaired at the start of Phase 2.
- The 9 failures of the workspace run: `handoff_link…`, `stable_copy…`, `ac24b…`, `mass_delete…` fail at the base too. Under load only, 5/5 alone:
  two of `background_claude`, `finds_capable_cli…`, `burst_fires_once`. `a_device_found_over_mdns…` passes 3 of 5 alone; not compared with the
  base, but no sync file differs from it.
- Open: `muyad` never turns its debug log on, so the line per request of §9 is not written anywhere yet.
- The harness of `the_real_pi_uses_an_attached_tool` links Node.js into its own `bin`; no assertion changed.
- Independent security review of the proxy (slice B): 0 Critical, 0 High, 1 Medium, 2 Low. Repaired at the start of slice D.
- Slice C: an edit forgets the held key of a provider; with the vault locked it is taken again at the next unlock.
- Slice B: not strictly held: "at most 256 KiB waits per request". The connection buffer is 64 KiB, but one read piece of the HTTP client (up to
  about 400 KiB, no setting) can wait beside it. AC-10 passes: 1.2 MB of 50 MiB left the provider, memory grew by 2.9 MB.
- Slice B: loopback addresses never go through an HTTP proxy. A refused metadata or reserved address answers `unreachable`.
- Slice A: `model_fetch.js` opens a connection of its own for each request (`agent: false`), so no HTTP proxy setting of Node applies.
- Slice A: `muyad` has `tokio-rustls` as an optional dependency of `test-hooks`, for the fake provider's HTTPS. Not in release builds.
All in PRD §15.5 (D1 to D20). Not open to redesign: no Claude plan sign-in, bridge or relay in Pi (§1.5).
- Deviations accepted on 2026-12-24, all without a change of the operator's intent:
  - AC-36: one line in the stand-in `claude` of `verify-background-agents.sh`, so that it takes `--setting-sources` in front of `auth`. No check changed.
  - `muya-mcp/tests/connect.rs` holds the hash of the tool list as a literal; it was updated for the two new tools (`0ee031c8`, 63 tools).
  - `proposedBy` has one more stored field, the verified session; `get` hides it.
  - `keysToDelete` in `agent-config.json` holds ids of vault entries whose deletion had to wait for an unlock. An outside edit of the file can
    make Muya delete a provider key that no record uses. It cannot touch other vault entries, or a provider that still has a record.
  - An imported variable name is taken only if it is conventional (upper case, digits, `_`) and does not look like a key; otherwise the hint
    says "from a variable".
  - An identical repeated proposal changes nothing (no new `rev`); a changed one is taken at most every 10 seconds.
- Reviews of the engine (proxy, records, provider test and Claude sign-in, import and proposals): 0 Critical, 0 High. Every Medium and Low
  finding is repaired. No negative control exists for two of them: the test folder's 0700 from the moment of creation, and a settings file
  whose write fails half way; the last review confirmed both by reading.
- Addition approved by the operator on 2026-12-24: agents get model names from a live list, never from a tool description, because names go
  out of date. Cause: an agent asked for `mythos-5.2` and got an idle agent with an error that named no valid model.
  - `model_provider_list` (not released yet) becomes `background_agent_models`: the models of Claude Code, of Pi and of the operator's providers.
  - Claude Code gives its list through the `initialize` control request, without a request to a model (0.3 s with 2.1.358).
  - The list is no whitelist: Claude Code accepts full ids that it does not list. Such a name is tried, and the answer says so.
  - A run whose model is refused is `failed`, and its error names the valid ones. A Pi model without a sign-in or key is refused at the start.

## Probes (2026-12-24, throwaway `HOME`, dummy values, local fake server)
- Claude Code 2.1.358: without user settings neither `auth status` nor `-p` finds a sign-in from there. The fields of PRD §7.9 are enough
  for a request; hooks do not run. Not probed: read-only roles together with these fields (AC-59).
- Node 24.18: a replaced `fetch` over a Unix socket streams and stops; the kernel names the caller, a child has another id. Not tried in Pi (AC-61).
- Sandbox file rules on stand-in state files: reading, writing and replacing denied. Not tried: the socket from inside the sandbox (AC-51).

## To record before Phase 1 changes anything
- The failures of `cargo test --workspace --no-fail-fast` at the base (code of `4945026`): 1571 passed, 8 failed, 45 ignored. Failing on
  5.0.26 as well: `handoff_link…`, `stable_copy…`, `ac24b detach_stops_output…`, `mass_delete_waits_for_confirm` (not every time). Only under
  load, pass alone: `sessions…5x_faster`, `vault_sync::watch::obsidian…`, `vault_sync::watch::note_change…`,
  `applying_a_sync_does_not_echo_changed`.
- The arguments and environment names of a Pi start without a provider (AC-23).
- The tool list golden and its hash (AC-46).

## Closing run (2026-12-25, everything merged, code of `236964f`)
- Rust: 1886 passed, 6 failed. Two were faults of new test setups and are repaired. The others fail under load or now and then, on 5.0.27 too:
  `mass_delete_waits_for_confirm`, `an_item_that_takes_too_long…`, two of `vault_sync::watch`. Swift: 631 passed.
- Live checks without a failure: background agents 122, agent configuration 191, change of the master password 40, vault unlock 7, secrets 14,
  model providers 8 suites with the real Pi. Classic opens a vault after a change.
- Not tried: a real company gateway address with its key; a Pi sign-in with ChatGPT; a real screen of OpenCode 2.

## Open items
- PRD §17, questions 1 and 3, each owned by an agent with a default.

## Review for 5.0.28 (2026-12-25)
- An idle agent whose access ended by a lock or a switched-off provider is started again with its next message, with new access or the reason why not.
- The chosen model stays when the list of ChatGPT models arrives late. A provider test ends with its daemon, and one whose form was closed early is cancelled.
