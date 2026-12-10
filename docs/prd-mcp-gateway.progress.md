---
status: active
prd: docs/prd-mcp-gateway.md
started: 2026-12-10
---

## Phase Outputs
PRD drafted 2026-12-10 (spec-first-feature Phase 2a research → 2b draft → 2c checklist). Three PRD phases:
Phase 1 native sidecar ships (AC-1 to AC-12), Phase 2 catalog + meta-tools without the broker (AC-12 to AC-30),
Phase 3 broker audit + live verify + release prep 5.0.15 (AC-12, AC-31 to AC-43). `prd-run` fix loops are capped
at 4 rounds per phase. Next: `software-architect` acceptance gate, then `prd-review`, then `prd-run` on
`feat/mcp-gateway` cut from `origin/main` `ce8c3b9` (5.0.14).

Mechanical pre-gate, 2026-12-10: `jev-prd-check.py cites` 63 cites, 0 broken (working tree) and 0 out of range
against `origin/main`; `prd-lint.py` full, 0 P0, 0 P1. `jev-prd-check.py ac` not run.

To record before Phase 1 changes anything (PRD §10): the base commit id, the `cargo test --workspace
--no-fail-fast` failure list at base, the `e2e-ssh/run.sh agent` result at base, the classic binary's
`--version` hash (AC-4), and `muyad`'s resident memory at base (AC-39).

## Changes
| Date | File | What changed | AC |
|---|---|---|---|
| 2026-12-10 | docs/prd-mcp-gateway.md | PRD written | all |

## Decisions
- Intent Lock closed 2026-12-10 (PRD §1.5). No technical question goes back to the operator.
- The review `docs/plans/mcp-gateway-p0-p1-review.md` overrides the input plan where they differ (PRD §0, §15.5):
  search and describe run in the sidecar (D1), only `gw.record` is added to the broker, the direct path keeps
  `reject_unknown_args` (D7), the tool mode is read from `~/.claude/muya-app.json` (D8), the protection gate
  covers `src/` and `src-tauri/src/` (AC-12).
- Drafter decisions beyond the review: compact mode lists 7 tools including `bridge_send` (D9, AS4); destructive
  hints extended by `update_secret`, `compact_session`, `ssh_scp` and left unknown for the seven
  arbitrary-command tools (D12); the audit records meta-tool calls only (D15); UTC day files (D17).
- Release: Phase 3 ends at release prep. Publishing 5.0.15 is the operator's step, on the other Mac.

## Open items
- A second marker `docs/prd-mcp-gateway-p0-p1-5-0-15.progress.md` (`status: active`, three-line stub PRD) exists
  untracked; left untouched (PRD AS13).
- PRD §17 open questions 1 to 4, each owned by an agent with a default already in an AC.
