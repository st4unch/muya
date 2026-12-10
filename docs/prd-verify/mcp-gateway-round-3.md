# prd-review round 3 — docs/prd-mcp-gateway.md (fable subagents, origin/main ce8c3b9)

Reviewer A: APPROVE, score 94, P0 = 0. Devil's advocate: P0 = 1. Combined: CHANGES REQUESTED, P0 R3DA1.

## Reviewer A (P1/P2)
- R3-1 P1 [AC-27(d), AC-51] enum half of schemaMismatch never asserted. Assert `["status"]` for `track_plan {"title":"t","status":"nope"}` in AC-27(d) and an AC-51 case.
- R3-2 P1 [§6.1 vs §5.4] schemaMismatch on a refused undeclared-key call unpinned (`run_tool {muya.ssh_run, {"zz":1}}`: ["alias"] per §6.1 vs [] per §5.4 order). Pin one value; add that call to AC-51.
- R3-3 P2 [AC-51] track_plan case lacks the throwaway cwd clause (handler writes docs/prd-t.md under cwd).
- R3-4 P2 [AC-17, §16.7 step 2] `--version` prints `muya-mcp <ver>`; serverInfo.version is `<ver>` — reword.
- R3-5 P2 [§9] state validation stays with each handler as in 5.0.14 (D39) vs MCP "servers MUST validate inputs".
- R3-6 P2 [§0 G7] annotate "reversed by D39".
- R3-7 P2 [§7.1 run_tool row] name the envelope exception (refused undeclared key → structuredContent.error vs direct plain text).

## Devil's advocate
- **R3DA1 P0 [AC-52, AC-7, AC-48]** failure defined only as `^test .* FAILED$`; a target that doesn't compile or aborts on a signal prints none; `grep -c SKIPPED` prints 0 on compile error. Phase 1 edits broker.rs, ac22.rs, launch_agent.rs with no compile criterion. Fix: `cargo test --workspace --no-run` exits 0; every test `ok` at BASE is `ok` now; no `could not compile` / `signal:` line.
- P1 BASE failure list from one run, bare names: take twice, key by crate::target::test, architect signs off entries in touched crates.
- P1 label rule (D37/DA16): label by text before first `: `; re-run a disagreeing branch run once; cap unstable share. (verify-durable-restore.sh:376,396 free-text detail.)
- P1 D37 escape must not apply to the classic oracle row: derive oracle version from BASE package.json (not hard-coded 5.0.14); missing oracle stops the run before Phase 1.
- P1 D35/AC-45: shipped binary proven by words only; release-v5.sh:48,93 rebuild on the other Mac; publish-v5.sh has no sidecar check. Option: record client versions + signed sidecar sha256 in an evidence file and run `MUYA_GW_SIDECAR=<signed file> verify-mcp-gateway.sh` in the release step; consider a publish gate on that evidence file.
- P1 D34: meta-tool own undeclared key (`run_tool {id, arguments, zz:1}`) refused though target is runnable; "dispatch and count" option never weighed against the lock (schema-only route: drop additionalProperties:false from the meta-tool schemas; reject_unknown_args passes schemas without it, muya_ssh_mcp.rs:815). Needs ruling — lock says function first.
- P1 wording: D39 "whatever a direct call would run, run_tool runs" false for unlisted bridge_* (prefix arm muya_ssh_mcp.rs:1158-1163) vs AC-26 not_found for muya.bridge_nope. Scope claim to catalog ids.
