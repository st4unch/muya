# prd-review round 2 — docs/prd-mcp-gateway.md (fable subagents, origin/main ce8c3b9)

Decision: CHANGES REQUESTED (score 88). P0: N1. Round-1 P0s V1, V2, V3, DA1, DA2 confirmed closed.

## Reviewer A
- **N1 P0 [§10 Phase 2/3 AC lists, AC-42]** Phase 3 edits the sidecar (audit sender, clientInfo capture) but its list omits AC-16, 18, 24, 26, 27, 28, 30, 44; the V2 "no request line whose op is not gw.record" clause only runs in Phase 2 where it is vacuous. AC-42 "fails no test that passed at BASE" excludes Phase 1–2 tests and the oracle tests are #[ignore]. Phase 2 edits app_prefs.rs + snapshot without a workspace-regression AC. Fix: add the eight ACs to Phase 3; reword AC-42 to "no failing test outside the recorded BASE failure list", run oracle tests with --include-ignored; add the workspace clause to Phase 2.
- N2 P1 [AC-37, §12.5] debug-log lines are `[<rfc3339>] <msg>` (native/crates/muya-core/src/debuglog.rs:97-112) → "exactly one line containing `] [gateway]`".
- N3 P1 [R24, §12.5, §16.5] named detector "pre-release live check connects current Claude Code and Codex" does not exist anywhere. Add it to docs/native/release.md with a grep in AC-49, or reword. NEEDS_DECISION.
- N4 P1 [§13 E21 vs §6.1, §7.1, AC-51] undeclared top-level key on a meta-tool returns early via reject_unknown_args (src-tauri/src/bin/muya_ssh_mcp.rs:846-848) — reply shape and audit outcome unpinned. Pin it; add case `run_tool {id, args:{}}` (reply text, outcome, unknownArgCount 1) to AC-27 and AC-51.
- N5 P2 §4.5 UC1 example: ssh_run requires only `alias`, not `command`.
- N6 P2 §6.2 `"mcpToolMode": 5` fails the whole parse and the next prefs.set rewrites neighbours to defaults — state it or lenient deserializer.
- N7 P2 AC-19 held-out 80 % floor has no route if a sound ranker scores below: architect ruling, table never edited.
- N8 P2 §0 A7 remark about unset CLAUDE_CONFIG_DIR is stale; AC-34 should say the subscribe connection stays open while gw.record is sent.

## Devil's advocate (P0 = 0; DA1, DA2 closed)
- P1 AC-8 self-check has a negative control for the version half only; add a stand-in with the right version and wrong tools/list expecting `stale sidecar`.
- P1 AC-41/AC-45: tie the driven binary to the bundled file (step-0 sha256 == shasum of bundle file); unusable MUYA_GW_SIDECAR = FAIL, no fallback.
- P1 AC-10 base run uses default SIDECAR (here reports `muya-mcp 5.0.12+tools-865da32e`; absent in fresh worktree) → base gets FAIL sidecar missing; "≥1 PASS" satisfied by pre-agent line (run.sh:65). Fix: base with SIDECAR=$MUYA_CLASSIC_ORACLE, ≥1 PASS after `--- Agent path`, no `sidecar missing` in base record.
- P1 AC-10/AC-47 "same set of PASS/FAIL lines" unstable: FAIL lines embed run text (run.sh:24), verify-durable-restore.sh:230,235-237 prints `(N tests passed)` for filters `-p muyad registry_`/`-p muya-core scrollback_`. Compare labels only (strip after `:` and counts) or forbid those name fragments.
- P1 Phase 1 prerequisites unnamed: docker works here (server 29.10.1, GUI present) but debian:12-slim not cached (registry pull + apt); AC-47 needs test-hooks daemons, hooks app, MUYA_OLD_BIN_DIR (verify-update-keeps-sessions.sh:3,525); D32 "stays open" has no owner/exit/link to the 4-round cap. Name prerequisites, owner, architect escape.
- P1 AC-44 can print 45 without requests reaching the stub (synthesized args die on early refusals; default {"ok":true} exercises error path). Hand-written argument and reply tables; assert ≥1 request line per tool with a broker op, exceptions listed.
- P1 AC-44 absent from Phase 3; add it, run against both AC-45 bundle files.
- P1 D24 collides with "no control may refuse or delay a call": run_tool {muya.list_sessions, {zz:1}} refused where direct call executes. Needs explicit ruling. Operator lock (§1.5): function first — a control must never refuse a call the direct path accepts.
- P1 R13 mitigation false: scripts/build-sign-notarize.sh:76-79 and native/scripts/e2e/build-classic-e2e.sh:21 still build/stage classic sidecar; a launched classic refreshes the same stable path com.staunch.muya/bin/muya-ssh-mcp with the frozen 45-tool binary → flip-flop, no detector. Correct R13, add §12.5 row.
- P1 D28(b) "blast-radius staging" for compact mode is unfalsifiable (no UI, default full); AS14 trigger never fires. Name who turns it on/for how long, or call it test-only scaffolding.
