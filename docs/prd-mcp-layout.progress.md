# MCP layout · design only

Reference — v5.0.20 screenshot and Swift sources, checked against ec18085b (5.0.22). The working branch predates these views. Implement on the current production line. No runtime changes in this proposal.

- [x] Trace the two data sources and per-owner controls. Keep them separate because inventory counts configurations across workspaces and the manager includes built-ins and client definitions.
- [ ] 1. In native/app/Sources/Resources/ResourcesPage.swift isolate the new navigation to scope .mcp. Keep Resources and fallback local list intact. Reuse inventoryRowSpecs, compareView and existing detail rendering. Restore selected key, query and scroll position per view. Refresh servers with refreshHealth and inventory with its existing scan.
- [ ] 2. Split GatewayManager.render into row models and a themed list with an optional inspector. Key client rows by client, full project path and name. Use a separate namespace for managed and built-in rows. Reuse clientStatus. Missing health means unknown. Only offer switches for managed, Codex and explicitly toggleable OpenCode entries. Keep Claude and built-ins read-only. Preserve disabled state, login for eligible OAuth servers, imported-only Move Back, edit, removal and error rollback. Reuse Import, server editor and creation flow.
- [ ] 3. Reuse PendingApprovalsView above the tabs, driven by gatewayNotice. Preserve session, network, program and arguments or host, vault names and delivery methods, and the consent hash of the displayed definition. Invalidate stale reviews. Keep pending rows inactive. Keep Control integration.
- [ ] 4. Separate GatewayCard call rendering from mode controls without duplicating loads. Reuse GatewayAuditSheet, GatewayHooksSheet, ModelSearchCard and the reply format row. Use Theme/Tokens.swift, ModalLayout.settingRow and Themed controls. Target 48 pt rows, 320 pt inspector, 13 pt titles, 12 pt secondary text. Collapse the inspector below 1050 pt of content width.
- [ ] 5. Add tests for duplicate names across roots, stale review, unavailable health, empty/error/loading, switch rollback and focus restoration. Extend verify-mcp-gateway.sh, verify-mcp-downstream.py and verify-mcp-pending-approval.sh under throwaway HOME. Check both themes at 900, 1440 and 1910 widths with VoiceOver and keyboard. Verify Resources still opens normally.

## Prototype verification

[Open the study](design/mcp/index.html) · [Dark](design/mcp/mcp-dark.png) · [Light](design/mcp/mcp-light.png)

Chrome with Playwright at 900, 1440 and 1910 × 900, dark and light. All 12 sample rows fit by y=796 without horizontal overflow. Searching tavily returned one row. Opened details, dismissed with Escape, reviewed a pending example from Inventory, rejected it, switched to Compare, filtered Activity to errors and selected Full. Visually reviewed both 1440 screenshots. Preview approval is a demo control only. Existing dialogs and real service operations are outside this mock.

## Approved expansion · implement alongside the redesign

- [ ] 6. Trace downstream catalog and dispatch in native/crates/muya-core/src/gateway/downstream, Full and Compact routes, existing audit and approval APIs. Document persistence, permissions and compatibility before changing code.
- [ ] 7. Implement validated local overrides and enforcement. Test original/alias collision, denied direct and routed calls, stale approval, schema change, restart, explicit false/zero and reset.
- [ ] 8. Implement Overview / Tools / Activity / Settings, tool editor, Test Tool and redacted history. Verify both themes with an isolated fixture server. Prove rejected calls never reach it, approved calls run exactly once and direct clients remain unaffected. Record measured results here.

## Implementation record (2026-12-16)

Working tree: local git worktree `scratchpad/wt-mcp`, branch `feat/mcp-layout` from origin/main ec18085b (5.0.22). Rust policies were built in a second worktree `scratchpad/wt-mcp-rust` (branch `feat/mcp-tool-policies`, same base) and merged in. No push, no release, no install.

### Step 6 · trace (done)

- Server identity today is `Definition.name` only (`downstream/config.rs:21`); the store is `<state>/gateway-servers.json`. Downstream tools never appear in `tools/list`: Full and Compact both reach them only via `search_tools` / `describe_tool` / `run_tool`, fed by the view file `~/.claude/muya-gateway-tools.json` (`downstream/mod.rs:149` projection) and the broker ops `gw.search`/`gw.describe`/`gw.run`. Client-relay servers (moved from Claude/Codex) are listed via `gw.client_tools` and dispatched via `gw.client_run`.
- Single dispatch point: `Gateway::run` (`downstream/process.rs:770`). Schema check `arguments_for` (`mod.rs:673`). `put` rebuilds records with empty tools (`mod.rs:231`), so policies must not live inside `Record`.
- Approvals today are per server (`AddedBy.approved_at`); no per-call wait exists. Audit: `~/.claude/muya-audit/*.jsonl`, fields whitelisted by `sanitize` (`gateway/mod.rs:68`), values never stored.

### Decisions

- **Policy store** = separate file `<state>/gateway-tool-policies.json` (0600, atomic temp+rename like `config::save`). Keyed by server name, bound to a *server identity* = sha256 of transport kind + command+args or URL (not env/sandbox, so editing a key reference keeps policies). If the identity differs (server replaced) the policies are reported `stale` and **not applied**; removing a server deletes its policies. Reason: a replacement server must not inherit aliases/defaults; a definition tweak should not silently drop a Disabled flag.
- **Policy per original tool name**: `alias?`, `description?`, `enabled` (default true), `ask` (default false), `defaults` (object). Missing tool after rediscovery → policy kept but marked `orphaned`, not applied. Defaults whose schema no longer validates → dropped at call time and flagged `invalid`.
- **Validation**: alias `[A-Za-z0-9_-]{1,64}`, unique among this server's original names and other aliases (exposed ids are `server.name`, so per-server uniqueness = global uniqueness). Defaults only for properties in the schema, each validated against that property schema; property names that look sensitive (password, secret, token, key, auth, credential, cookie) or `writeOnly`/`format: password` are refused; values containing `{{muya-secret:` refused.
- **Enforcement** in one helper `Gateway::effective(...)` used by projection (view file), `entries()` (search/describe/rerank), `client_tools`, and `run`: disabled tools are hidden everywhere and refused in `run` by alias *and* original id (`tool_disabled`); alias resolves to canonical before checks; defaults fill only missing keys (explicit false/0 win); `ask` parks the call as a pending call keyed by sha256(server, canonical tool, effective args), emits `muya://gateway-call-pending`, waits ≤ 45 s, deny/timeout → refused (`approval_denied` / `approval_timeout`). One approval = one invocation. Sidecar `gw.run` timeout raised accordingly.
- **Test Tool** uses the same `run` path through a new operator-only RPC `gateway.tool_test`, audited with `via: "test"`; payloads are not persisted.
- **Muya built-in tools and direct client servers**: read-only metadata; UI explains Muya controls only apply to calls routed through Muya.

### Status (2026-12-17) · done

Branch `feat/mcp-layout` (worktree scratchpad/wt-mcp), merged with origin/main 5.0.23 (f3795ab1). Nothing pushed or released.

- [x] 1–5 Tabbed page (Servers/Inventory/Activity/Gateway), 48 pt rows, 320 pt inspector (Overview/Tools/Activity/Settings), overlay with Back below 1050 pt, pending requests above the tabs — d68fb15d, f5e67977, 6155ef82.
- [x] 6–7 Rust policies, enforcement and six operator-only RPCs — 103c3df7, 2dde1399, edf7d7c0 (merge d6ac453b).
- [x] 8 Tools tab, tool editor, Test Tool, pending call approvals — 8bb5f0b7, c686e9a7, 4a733c0e, plus the editor fix below.
- Fix found in review: a save error stayed visible after the form changed (switches and parameter defaults did not clear it; the debug field hook skipped the typing path). Now every control goes through `edited()`; verify asserts it (T2).

Evidence on the merged branch (2026-12-17):
- Swift `build.sh test` 528 tests, 0 failures; `build.sh` OK.
- verify-mcp-tools 108 PASS / 0, verify-mcp-layout 96 / 0, verify-mcp-pending-approval 29 / 0, verify-resources-inventory 128 / 0 (each throwaway HOME, own sockets, fixture server).
- Fixture call counts (fixture's own counter): ask → Deny +0, Approve +1 exactly; disabled → refused by alias and by original id +0; Test Tool +1 (audit via=test); Test Tool on an ask tool Deny +0, Approve +1.
- `cargo test --workspace --no-fail-fast` 1203 pass / 1 fail / 28 ignored. The failure `an_unverified_caller_changes_nothing` also fails on untouched origin/main 5.0.22 on this machine (base run: 1175 / 3 incl. ledger + PTY timing).
- Screenshots: native/app/screenshots/mcp-layout-*.png and mcp-tools-*.png, dark and light, 900/1440 (layout also 1910). Reviewed by eye.
- verify-mcp-gateway GUI step 8 (sessionVerified) fails only when the script runs inside a Claude session whose id the throwaway broker cannot verify; environmental, not this change. Muya-owned audit lines carry no new key, so step 6's exact key set holds.

Open: VoiceOver pass not done; Control-page compact bar with pending calls not driven live; only string/integer/enum defaults driven live (others unit-tested); a pending call posts the system notification but no in-page banner text. No CHANGELOG entry yet (release owner writes it).
