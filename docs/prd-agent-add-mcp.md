# PRD: agents add an MCP server to Muya's gateway (5.0.20)

## Why

Muya's MCP gateway (Settings › MCP) already holds the operator's MCP servers, runs local ones in a sandbox and keeps
every credential in the vault. Today only the operator can add a server, by hand in the UI. When the operator asks an
agent "connect Tavily for me", the agent has to give instructions instead of doing it. This adds three Muya MCP tools
so an agent (Claude Code, Codex, opencode) can add, list and remove gateway servers itself, without ever holding a
secret.

## Scope

New tools, group `mcp`, appended after the 45 classic tools (the 45 and their golden stay byte-identical). Scope addition (operator, 2026-12-15): agents can also edit a server they added.

| Tool | Does |
|---|---|
| `mcp_add_server` | Adds one server (remote `url`, or local `program`+`args`) with an optional vault credential, discovers its tools, returns the tool ids. |
| `mcp_list_servers` | Lists gateway servers: name, kind, enabled, status, tool count, auth method, `addedByAgent`. No credential, no vault name, no command of an operator server. |
| `mcp_update_server` | Edits one agent-added server by name: `url` (remote) or `program`, `args`, `env` (local); the credential (`secret` + `sendAs`, or `sendAs: "none"` to drop it); `enabled`. Same validation as add. Atomic: a failed update (validation or first reconnect) leaves the old definition. |
| `mcp_remove_server` | Removes a server, only one an agent added. Operator-added ones are removed from the UI only. |

Rules (decided by the release owner, security):

- Credential = a **reference** to an existing vault secret by name plus how to send it: `bearer`, `header:<Name>`,
  `query:<param>`. For a local server the secret goes to an environment variable (`env: {VAR: secretName}`).
  The agent never passes or sees a value. Unknown secret name is a clear error that names no secret. No tool returns
  a credential value.
- Remote and local servers. Local ones run in the same Seatbelt sandbox as operator-added ones: an agent cannot turn
  the sandbox off or grant extra paths. All validation is `Definition::fingerprint` (the UI's).
- Names: UI validation; a name that exists is refused (never replaced).
- Caller must be a verified Muya agent session or agent tab (same binding as `run_with_secrets`); unverified refused.
- Each add and remove is written to the gateway audit (session = the bound caller) and raises an in-app and macOS
  notice. Settings › MCP shows "Added by agent <session>"; the operator can disable, edit or delete it. Editing in
  the UI makes the operator the owner (the agent mark is dropped).
- Decisions added by the implementer: at most 16 agent-added servers; a failed first discovery rolls the add back
  (no half-added server); agent-removal is bound to the stored `addedBy` mark, not to the name.

### Update rules

- Only a server with the `addedBy` mark; an operator-added server is refused with a message that points to Settings > MCP.
- The name is the key. No rename: the existing UI path does not rename either (Edit keeps the name), so a rename is
  remove + add. A local server cannot become remote or the reverse.
- `cwd` and description/label do not exist in a gateway definition (`Definition`, `config.rs`); adding them would be a
  second model, so they are not editable. Recorded as a decision, not a gap.
- `args` and `env` replace the whole list / map. Fields not given stay as they are.
- Any change to the definition is a new server for trust: a new consent hash and time, the cached tool list is
  dropped, a running connection is stopped, and the server is pending again (see Approval rules). An `enabled`-only
  change keeps all of it.
- Audit and notice carry the names of the changed fields only (`url`, `command`, `args`, `env`, `credential`,
  `enabled`), never a value, vault name or URL.

### Approval rules (security review, 2026-12-15)

An agent could attach any vault secret by name to a server it controls (an `https://evil` URL, or `curl` with
`env`), and the add called `discover()` at once: the value was sent before the operator saw anything. So:

- An agent-added server is stored PENDING: disabled, no tools, `addedBy.approvedAt` empty. Nothing is connected or
  spawned, no vault value is resolved, none of its tools is offered in search, describe, run or compact lists.
- The operator approves with one click in Settings > MCP (the row shows the host or program + args, the vault secret
  NAME and how it is sent, and "added by agent <session>"). Approve carries the hash of the shown definition; a stale
  hash approves nothing. Only then it is enabled and discovered. Reject deletes it.
- An agent `mcp_update_server` that changes url/program/args/env/secret/sendAs sets the server back to pending and
  disabled, stops its connection and drops its tools. An agent may set `enabled=false`, never `true` on a pending
  server. The operator's own toggle cannot enable a pending server either (Approve is the one way).
- Unrelated agent state is untouched: an `enabled`-only change on an approved server keeps its approval.
- Names are unique ignoring case. `mcp_list_servers` shows an operator server by name only.
- A remote host an agent adds must resolve only to public addresses: loopback, private, link-local and metadata
  addresses, `localhost`, and a name with any non-public answer are refused, at add and at url change.
  The gateway's pinned DNS (`remote.rs` `client`) already refuses non-public answers at connection time for every
  remote server; the agent check refuses the definition itself, earlier. Operator-added loopback servers still work.
  Tests may reach a loopback fixture only with the `test-hooks` feature plus `MUYA_TEST_AGENT_ALLOW_LOOPBACK`.
- **Superseded 2026-12-15 (operator decision, hot-fix `fix/gateway-operator-private-egress`):** the public-only rule
  above blocked company-internal servers (names on 10.x) for every server, the operator's included. Now every
  remote server, operator- or agent-added, may reach public and internal addresses (loopback, private, unique-local,
  CGNAT); cloud metadata, link-local, multicast, unspecified and reserved ranges stay refused for all, at add, at
  approve and at every connect (re-resolved and pinned each time, `remote::vet_addresses` / `remote::denied`).
  For an agent-added internal host the operator's approval is the control. `MUYA_TEST_AGENT_ALLOW_LOOPBACK` is
  gone. Accepted risk: after approval a name may re-resolve to an internal address and receive the named secret.
  OAuth discovery keeps its no-inward-pivot check on address literals (`remote::private_address`).

Re-review additions: approve re-resolves the host and refuses any non-public answer (DNS rebinding between add and
approval); every connect re-resolves and pins to the vetted addresses (`remote::vet_addresses`, covers v4/v6, CGNAT,
unspecified, v4-mapped); a record saved before approval existed (`addedBy`, no `approvedAt`) is normalized to
pending/disabled/no tools on load and filtered from `entries` and the projection; `caller_for` maps an unsigned peer
to Operator only in debug or test-hooks builds.

### Naming decision

The local server's command is the argument `program`, not `command`: the extra `command` property in two more tools
pushes `run_with_secrets` out of the top three of the frozen search table (query "run a command with a stored
secret", `muya-tool-catalog/tests/search.rs`), and that table is a contract. The stored definition still says `command`.

## Non-goals

No new UI page, no OAuth servers from an agent (OAuth needs the operator's browser), no editing of an existing server
by an agent, no reading of any vault value, no second add path (the operator's `put` is reused).

## Integration (evidence)

- Operator add path: `gateway.server_save` -> `Gateway::put` (`native/crates/muya-core/src/gateway/downstream/mod.rs`,
  `put`), validation `Definition::fingerprint` (`downstream/config.rs`), discovery `Gateway::discover`
  (`downstream/process.rs`). The agent path calls the same checks (shared `precheck`) and the same persist.
- Caller binding: `bind_by_ancestry` in `handle_request_from` (`muya-core/src/broker.rs`, same identity as
  `bind_cli_caller`); `gw.*` ops are answered in `gateway::handle` (`gateway/mod.rs`) with that verified caller.
- Audit file family: `gateway/audit.rs` (`record_gateway_event` is the model for the new record).
- Events to the app: `Gateway.emit` -> `muya://gateway-*` -> `Model.swift:566` -> `Notifications.swift gateway()`.
- UI: `app/Sources/Resources/GatewayManager.swift` row details line.
- Sidecar tool list and dispatch: `muya-tool-catalog/src/{muya_tools,meta,entry}.rs`, `muya-mcp/src/{gateway,main}.rs`.
- Skill text: `claude-plugin/muya-mcp/skills/muya-mcp/SKILL.md`.

## Protection list (must not change)

Operator add/edit/enable/remove/discover (`gateway.server_*`), Move / Move Back of client servers, OAuth login and
refresh, the gateway audit format of existing records, the 45 classic tools and `tools-list-45.json`, the stored
`gateway-servers.json` format of existing records (new field is optional and skipped when absent).

## Acceptance criteria (binary)

1. AC1 `mcp_add_server` with bearer, `header:X-Key` and `query:tavilyApiKey` each stores only the vault name; the
   sentinel secret value appears in no reply, audit line, config file or event.
2. AC2 Unknown secret name -> error, nothing stored. Duplicate name -> error, existing record untouched.
3. AC3 Unverified caller is refused for all three tools before any change.
4. AC4 A local server added by an agent has `sandbox.enabled == true` and no extra paths; a request asking otherwise
   is refused by the schema.
5. AC5 `mcp_remove_server` removes an agent-added server and refuses an operator-added one.
6. AC6 Add and remove each write one audit record with the caller session and emit one `muya://gateway-*` event.
7. AC7 Headless verifier: an agent adds a local fixture and a remote fixture needing `?tavilyApiKey=` from a vault
   secret, calls a tool on each through the gateway, removes both.
8. AC8 The 45-tool golden is unchanged; the release list has 45 classic tools, four agent server tools and four gateway tools including the reply-format selector; all muya-core, muyad, muya-mcp tests pass.
9. AC9 `mcp_update_server` edits each of url, command/args/env, credential (each of the three kinds) and `enabled` of
   an agent-added server; the next call uses the new definition.
10. AC10 Updating an operator-added server, an unknown secret, an unknown server, a kind switch or an invalid value is
    refused and the stored record is byte-identical afterwards (also when the first reconnect fails).
11. AC11 A changed definition gets a new consent hash, an empty-then-rediscovered tool list and a stopped old
    connection; an `enabled`-only change does not.
12. AC12 Each update writes one audit record and one `muya://gateway-agent-updated` event holding changed field names
    only; the sentinel secret value is in no reply, audit line, config file or event.
13. AC13 Headless verifier: add -> update (remote fixture to another vault secret; local args) -> call uses the new
    definition -> remove (each add/definition change is approved through `gateway.server_approve` first).
14. AC14 A new agent-added server is pending: a loopback fixture receives no request and no secret, a local program is
    not started, `run`/`search`/lists offer none of its tools, and the vault is not consulted.
15. AC15 `gateway.server_approve` with the shown hash enables and discovers it; a stale or missing hash, or a server
    that is not pending, changes nothing. `gateway.server_reject` deletes a pending server. Both are app-only RPCs.
16. AC16 An agent update of url/program/args/env/secret/sendAs puts the server back to pending, disabled, tools
    dropped, no request sent; `enabled=true` on a pending server is refused with "pending operator approval in
    Muya > Settings > MCP"; `enabled=false` is allowed; the operator's toggle cannot enable a pending server.
17. AC17 Names collide ignoring case; an operator server appears in `mcp_list_servers` as name only.
18. AC18 An agent-added remote host that is (or resolves, per injected answers, to) a loopback, private, link-local or
    metadata address, or `localhost`, is refused; one all-public answer passes.
19. AC19 The Settings row shows Approve / Reject with host or program+args, secret name, how it is sent and the
    agent's session; the notification says approval is needed.
