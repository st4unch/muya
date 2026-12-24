---
status: active
prd: docs/prd-agent-model-providers.md
started: 2026-12-24
tier_acknowledged: config
max_retries_per_phase: 4
phases:
  phase-1:
    status: in_progress
    checkpoint: "f318b41"
    retries: 0
  phase-2:
    status: pending
    retries: 0
  phase-3:
    status: pending
    retries: 0
  phase-4:
    status: pending
    retries: 0
---
<!-- Created by Claude — Classification: INTERNAL -->

## State
PRD v0.6 of 2026-12-24 on `feat/agent-model-providers`, base `09f0462` (Muya 5.0.26). No code exists.
Review round 1: 66/100, 8 P0. Round 2: 82/100, 4 P0. Round 3: 88/100, 1 P0. Round 4: 92/100, 1 P0.
Confirmation of round 4: APPROVE, 96/100, 0 P0, 0 P1, 1 P2 (adopted as AC-71). The review is done.
Phase 1 engine (AC-1 to AC-24, AC-49 to AC-57, AC-60 to AC-62, AC-64, AC-65, AC-69 to AC-71), Phase 2 Configuration area (AC-25 to AC-36,
AC-58, AC-59, AC-63, AC-66 to AC-68), Phase 3 import (AC-37 to AC-40), Phase 4 proposals (AC-41 to AC-46). Retired: 47, 48.

Next: Phase 1, starting with the test rig and AC-61. The operator approved the start on 2026-12-24.

## Entry condition for Phase 1
The separate file-tool containment fix has landed on this branch, with its tests. Commit: `f318b41`.

## Release gate
RG-1: not run
Early probe: not run

## Real-Pi and real-Claude tests
A phase closes only with the command and result line here. "0 tests run" is a failure.

| Phase | Criteria | Command | Result |
|---|---|---|---|
| 1 | AC-13, AC-18, AC-51, AC-61 | PRD §11.1 | not run |
| 1 | AC-65, AC-70 | PRD §11.1 | not run |
| 2 | AC-34, AC-59, AC-63 | PRD §11.1 | not run |

AC-61, socket and loopback comparison: not run. If only a socket step fails, Phase 1 stops and the PRD is revised (§10).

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

## Decisions
All in PRD §15.5 (D1 to D20). Not open to redesign: no Claude plan sign-in, bridge or relay in Pi (§1.5).

## Probes (2026-12-24, throwaway `HOME`, dummy values, local fake server)
- Claude Code 2.1.358: without user settings neither `auth status` nor `-p` finds a sign-in from there. The fields of PRD §7.9 are enough
  for a request; hooks do not run. Not probed: read-only roles together with these fields (AC-59).
- Node 24.18: a replaced `fetch` over a Unix socket streams and stops; the kernel names the caller, a child has another id. Not tried in Pi (AC-61).
- Sandbox file rules on stand-in state files: reading, writing and replacing denied. Not tried: the socket from inside the sandbox (AC-51).

## To record before Phase 1 changes anything
- The failures of `cargo test --workspace --no-fail-fast` at the base (code of `f318b41`): 1571 passed, 8 failed, 45 ignored. Failing on
  5.0.26 as well: `handoff_link…`, `stable_copy…`, `ac24b detach_stops_output…`, `mass_delete_waits_for_confirm` (not every time). Only under
  load, pass alone: `sessions…5x_faster`, `vault_sync::watch::obsidian…`, `vault_sync::watch::note_change…`,
  `applying_a_sync_does_not_echo_changed`.
- The arguments and environment names of a Pi start without a provider (AC-23).
- The tool list golden and its hash (AC-46).

## Open items
- PRD §17, questions 1 and 3, each owned by an agent with a default.
