# prd-review round 1 — docs/prd-mcp-gateway.md (fable subagents, code truth origin/main ce8c3b9)

Decision: CHANGES REQUESTED. P0: V1, V2, V3, DA1, DA2.

## Reviewer A (structure / discipline / implementability / durability)
- **V1 P0 [AC-18, §5.1, §5.5, §7.1]** AC-18 demands `has no argument 'zz'` for all 45 tools, but `ssh_list_servers, list_sessions, list_secrets, list_operations, schedules_list` have no `properties`; `reject_unknown_args` returns Ok then (src-tauri/src/bin/muya_ssh_mcp.rs:818-820). Fix: byte-equal-to-classic for all 45 against one stub; fixed text only for the 40; correct §5.1/§5.5 rows. NEEDS_DECISION sub-item: §7.1 `run_tool` rule for a schema without `properties` (direct call accepts `{zz:1}`) — pin with an AC-27 case.
- **V2 P0 [AC-26, AC-27, AC-30, §5.4, §14, R2]** "no broker contact" after search/describe contradicts Phase 3 `gw.record` (sent after every meta call incl. not_found, AC-33). Fix: "no request line whose op is not gw.record, and no connection before the reply line is written"; align §14 and R2.
- **V3 P0 [AC-34]** secrets_parity recipe registry is a stand-in `claude` listing only `fake-sess` (:65); judge_claim returns Unknown for unlisted ids (broker.rs:4598-4606) → ancestry → `fake-sess`. Registry comes from `claude agents --json` on PATH. Fix: stand-in `claude` lists session S with the test pid, assert session == S; unverified half: broker PATH without claude or stand-in printing `[]`.
- V4 P1 [§6.1, §7.2, AC-32/33] `unknownKeys` dropped by sanitizer; no AC asserts `outcome`/resolved `tool`; whose args argsSummary describes unstated. Add via × case → tool/outcome/argsSummary table, exempt unknownKeys, assert outcome for ok, tool_error, protocol_error, not_found, invalid_arguments.
- V5 P1 [AC-21] "at most N" passes a build ignoring limit. Query matching ≥10 entries; exact counts 5/3/1/10.
- V6 P1 [AC-39, §10] memory half has no command/BASE procedure. Name it (`ps -o rss= -p <muyad pid>` at t+60 s, 3 starts, named throwaway stack); add BASE RSS capture to §10.
- V7 P1 [§7.1, AC-14, AC-22] 45→group assignment not given (usage, track_plan, broadcast, http_request, open_terminal ambiguous). Add table, assert in AC-14. NEEDS_DECISION.
- V8 P2 [AC-36] unwritable-dir condition vacuous on a stub broker; move to real test broker or drop.
- V9 P2 [§7.2, AC-31] reserved gw.search/describe/config with unparsable config: answer `unknown op` in the gw. branch or fall through? NEEDS_DECISION.
- V10 P2 [§7.1, D2] pin search_tools text line format, stop list, suggestions rule.
- V11 P2 [§3.5 C3, D-2] lead refutations with the failure mode, not "verbatim move suffices"/own rule.

## Devil's advocate
- **DA1 P0 [AC-7, AC-10, R3]** muyad/tests/broker.rs:43-45,128-130 and ac22.rs:211-215,250-253 print SKIPPED and pass when the binary is missing. Fix: remove skip branches (failed build panics), require zero `SKIPPED` lines; same for the e2e path in AC-10.
- **DA2 P0 [§11, §12.5, AC-41]** shipped artifact never verified after Phase 1: no AC builds the release/bridge flavour (release-v5.sh:48,93) with Phase 2–3 crates or runs the bundled binary's `--version`/`tools/list`; bundle.sh has no sidecar freshness gate. Fix: new Phase 3 AC (shipping-flavour bundle; bundled `--version` = AC-17 hash and 5.0.15; tools/list byte-compare); AC-41 pins the binary it drives.
- P1 direct-call parity: no per-tool comparison of broker request line + result, new vs classic BASE binary on a scripted stub. Add to Phase 2.
- P1 run_tool hides the client-visible tool name: permission rules/PreToolUse hooks keyed on `mcp__muya-mcp__<tool>` don't match; headless sessions may stall on a prompt. §7.1 must give the three description texts verbatim (hashed, final) incl. "call listed tools directly"; §9, §12 row, §17.5.
- P1 stable-copy facts wrong: refresh runs in the new muyad at its own start (native/crates/muyad/src/main.rs:85-93), not at app launch; fix §5.1, Use case 4, §12.5 recovery; add AC that the 5.0.15 sidecar reaches the stable path.
- P1 workspace member side effects: `native/target/debug/muya-ssh-mcp` activates dormant branches in verify-durable-restore.sh:24 and verify-update-keeps-sessions.sh:94; .github/workflows/ci.yml runs no native tests (§12.5 "detected in CI" false); classic compiles modified muya-core but no AC runs `cargo test` in src-tauri. → §5.3, AC-7, AC-42, §12.5.
- P1 10yr: hand-rolled server tops at protocol 2025-11-25; no risk row/trigger/detector for clients dropping older revisions. §12 + §16.5.
- P1 10yr: "final" contracts unspecified: id split rule (MCP allows `.` in tool names; split on first `.`?), how P2 broker-held tools join the sidecar index, stale handover docs (CLAUDE.md classic-sidecar line, SKILL.md) not in §5.3.
- P1 option-trail D6: missed `[profile.sidecar] inherits="release"` (lto, codegen-units=1, strip=true) built with `--profile sidecar`; adopt or refute specifically.
- P1 option-trail D10/D4: missed carrying the summary on run_tool's own forwarded broker request; D9 "no compact mode in 5.0.15" rejection weak.
- P1 assumption: classic oracle in src-tauri/target/debug may be the prebuilt binaries/ copy (broker.rs:35-37); pin how the oracle is built and prove via its own --version (§10, §17.5, R15).
- P1 evidence: "30–50 tools"/"48 KB" overstated for default full; "keep 3–5 most-used" unsupported; AC-19 synonyms tuned to own rows → add held-out rows.
- Existential fit: Phase 1 unconditionally worth it; Phases 2–3 value is the P2 foundation — say so in §1/§3 (§0 row, lock not reopened).
