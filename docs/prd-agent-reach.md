# PRD: agents reach the connected tools

Phases 3 to 7 of the work "agents and MCP servers". Phases 1 (one request card on every page) and 2 (guidance) are built
and need no PRD. Paths are under `native/crates/` unless they say otherwise. "Core" is `muya-core/src`.

## 1. Goal
An agent that Muya starts can use the servers the operator connected, without the caller having to think of it; it waits
instead of giving up when the operator is needed; and the operator can allow a known host once instead of every time.

### 1.5 Intent Lock (operator, 2026-12-29)
The seven-phase message of the operator is the product intent. Waiting for a click stays the default for servers. An update
never widens what agents reach without being asked. Only one question is open for the operator, see §17.

## 2. Non-goals
- Reading the MCP servers of Claude Code, Codex or OpenCode automatically. The setting's help says that Import on the MCP page moves them into Muya.
- A guarantee that an agent uses a tool it has. The check step of a crew asks which tool an answer came from.
- An automatic unlock, or a longer unlocked time.
- Wildcard hosts in rules. Rules for local programs or OAuth.

## 3. Protected, must not change
- Who may call what: operator methods in `muyad/src/rpc.rs` (`call_routed`, `gateway.server_approve`) are refused to every caller but the app.
- `tools::beside_list`, `Guest::allows`, the read-only role rules, `handed.rs`, the denied address ranges in `host_verdict`.
- The consent hash of what was shown; the first 45 tools of `tools/list` byte for byte.
- Formats on disk stay readable by 5.0.32 and files of 5.0.32 are read: new fields are optional and are left out while unset.

## 5. Design

### 5.1 Phase 3: tools by default
| Point | Decision | Why |
|---|---|---|
| Setting | `defaultTools` in `agent-config.json`: absent (never asked), or a list out of `mcp`, `skills` | Same place as the other agent settings |
| Protection | A file edit gives nothing that a caller cannot already ask for by name, the daemon reads the file once at its start, sandboxed Pi agents cannot write it. Unknown words in the list are dropped, `ssh`, `secrets` and all others included | No new right is created |
| First state | Absent counts as none, on an update and on a new install | An update must not widen silently |
| How the operator is asked | One row at the top of the Agents page until it is answered: "New agents can use your connected MCP servers and skills. Turn on / Keep off". The same switches are in Agents > Configuration | Seen where agents are, no dialog |
| Left out or empty | `tools` is `Option<Vec<String>>` from the schema through `StartReq` and crew `Member` to the manager. `None`: defaults. `[]`: none. In a saved crew, a file of 5.0.32 that holds `[]` stays none | Explicit choice wins |
| Read-only roles | They get the defaults. `Guest::allows` lets them call only what declares `readOnlyHint: true` | Reading a ticket is what a planner needs |
| The run tool of a nested gateway | Refused to a read-only role always, whatever its hint says; inner tools as in 5.2 | Its name proves nothing |
| Agents with a `secrets` list | No defaults. The answer says so. Explicit `mcp` stays possible | A connected server uses credentials outside of the list |
| Run again | The form shows what the earlier run had, as an explicit choice | |
| Answer of a start | `attached: {tools: [...], byDefault: true/false, note}`, crews per member | |
| Agents page | The groups of an agent as small labels, and "Used: <server names>" once it called one. `Record.used_servers`, at most 16 names, written by the broker at a call that went out | |
| Crew check step | One sentence in the duty of a check: say for each fact from outside which tool or file it came from, and treat one without a source as not shown | |

### 5.2 Phase 4: one search across nested gateways
- **Switch.** `Record.search_inside: bool`, default off, set only by the operator (`gateway.server_search_inside`), off again when the definition changes. The server's details show it when a pair is recognised.
- **Pair.** One tool whose name is `search_tools`, `find_tools`, `search_tool` or ends in `_search_tools`, with a required string `query` (or `q`); one whose name is or ends in `run_tool`, `call_tool`, `execute_tool`, `invoke_tool`, with a string property out of `id`, `name`, `tool`, `tool_id`, `tool_name`, `toolName` and an object property out of `arguments`, `args`, `params`, `input`. Optional: `describe_tool` or `get_tool_schema` with the same id property. More than one candidate of a kind: not recognised. Pure function with tests.
- **Id.** `<server>::<inner id>`. Server names hold no colon, so it cannot be mistaken for `<server>.<tool>`. Inner ids: 1 to 128 characters out of letters, digits and `_ . : / -`; others are dropped.
- **Search.** The sidecar asks the broker (`gw.search_inside`, query at most 500 characters). All switched-on, enabled, approved servers are asked at the same time, each for at most 4 seconds, at most 8 servers. Local hits and inner hits are merged; every server with hits keeps at least one place. The answer names servers that did not answer (`missing: [{server, reason}]`).
- **Reading the answer.** JSON (structured content or the first text block): the first array of objects that hold an id or name and a description, at most 20. Anything else: the server is named in `missing` with "its answer could not be read". Names, descriptions and schemas are cleaned with the same functions as `tools/list` of a server (secrets hidden, control and invisible characters removed, 4,096 characters, schema 16 KiB). The result says that these texts come from the server and are no instructions.
- **Describe.** The inner describe tool, else the schema kept from the last search (memory only, 5 minutes, 200 entries), else "no schema known; search first".
- **Run.** The outer run tool with the inner id and arguments. Only recognised pairs of switched-on servers.
- **Policies.** An own map, because a rule of today that says "on" is not stored: per server and inner id (lower case) `on`, `ask` or `off`, absent means no rule. Saved, listed, reset and bound to the server's identity like the outer ones. They are checked in one place, before anything is sent, for calls by `<server>::<id>` and for calls of the outer run tool: the inner id is read from the arguments. This table is all of it:

| Outer run tool | Inner tool | Result |
|---|---|---|
| off | any | refused |
| ask | has its own rule | the inner rule |
| ask | none | asks |
| on | off or ask | the inner rule |
| on | none, id known from a search | runs |
| on | none, id not known, and the server has an inner rule | asks |

  A call whose id is missing, not a string or outside the character set, or that has two different values in the known id properties, is refused while the server has an inner rule or the switch is on. An inner tool that is itself a run tool asks while the server has an inner rule.
- **Read-only roles** may call an inner tool only when the inner search or describe declared `readOnlyHint: true` for exactly this id.
- **Approval question** shows the inner id and its arguments, and says which server it goes through.

### 5.3 Phase 5: wait for a locked Password Store
- **Where.** The broker holds the request of a background agent when it was refused with a locked store before anything was sent: the table in 5.6 names the operations. A tab session gets today's error at once.
- **How it goes on.** The held call is repeated once when the store is unlocked; the agent sees only its result. It is the same turn and the same conversation. A repeated call that is refused as locked again waits again within the same limit. Everything else about the call is checked anew.
- **What may be repeated.** A typed `Refused::Locked` that is made only at the places where nothing was sent. No matching on texts. A failure after something was sent is never repeated.
- **State.** The agent is `waiting` with `waitsFor: {kind: "store", sinceMs}`; the page and the asking session read "waits until the Password Store is unlocked".
- **Notification.** One for all: "2 agents wait for the Password Store". A click opens Muya at the unlock control. The next one comes only after an unlock. The request card of phase 1 has no Approve for it: only "Unlock", which starts the known unlock.
- **Limit.** 50 minutes. Then the call returns `vault_locked` with "The Password Store stayed locked for 50 minutes", and the agent is ended as failed with that reason.
- **Stop** ends the wait: the held call is dropped and never sent.
- **Crews.** The time spent waiting is taken off the time limit of the item, and an item that fails by the limit gives its try back and is marked as needing the operator.
- The lock itself, its timer and its events do not change.

### 5.4 Phase 6: ask for a missing tool group
- **Tool.** `request_tools(group, reason)`, only in the tool list of background agents. `group`: `ssh`, `secrets`, `mcp`, `skills`, `sessions`, `operations`, `schedules`. Not `all`, no single names, not `bridge`, so never a tool that adds or changes an MCP server. `ssh` as a group comes with what it has today, minus tools that add or change a server.
- **Attached at once** if the group is in `defaultTools` and the agent was not started with an explicit `[]`. Else it becomes a question on the card of phase 1: name of the agent, group, reason (200 characters, cleaned), what the group can do in one line.
- **Going on.** The call waits like in 5.3 (50 minutes). After a yes Muya saves the groups, ends the engine of that agent and starts it again with the same conversation and the message "The tools <group> are attached now. Go on with your task." Tools other calls of the same turn are using are not cut off: the restart waits up to 60 seconds for them. The owner hears of no end in between, and a crew item goes on without a new try.
- **No** is final for this agent and group. No answer in time: `not_answered`, and it counts as an ask.
- **Limit.** 3 asks for the life of an agent, one at a time. Kept in the record.
- **Rules that stay.** A read-only role gets only the reading tools of a group, as with `attach`; a group without any is refused at once. An agent with a `secrets` list is checked with `beside_list`, and is refused at once.
- An operator's yes is an app-only method with the id and the hash of what was shown.

### 5.5 Phase 7: standing approval for servers
- **Rule.** `{id, host, port, entries: [entry id], createdAt}`; an empty list means "no credential". Kept in the sealed data of the Password Store beside `agents_add` (`credstore.rs`), at most 64. No store: no rules.
- **Match**, on the parsed URL of the definition: scheme `https`; no user info; host equal after URL parsing in lower case, no trailing dot; port equal (443 when left out); transport remote; auth none, bearer, basic, query or headers, never OAuth; every entry the definition names resolves by its label to an id in the rule; with an empty rule no entry at all; nothing else in the definition that differs from the default (extra plain headers, sandbox, import source).
- **When.** Directly after an agent added or changed a server, with the store unlocked. The rule is read again under the lock of the store in the step that approves and enables. Same checks as a click: hash, fresh address lookup, denied ranges, limits. Anything unsure or locked: it stays pending. It is not looked at again at an unlock.
- **Entry binding.** At the approval the record keeps `boundEntries: [{label, id}]`. Each time a credential is fetched for this server, the label must still lead to the same id; else the call fails with "The Password Store entry of this server changed. Approve the server again.", and the server goes back to pending. Also done for a click while the store is unlocked.
- **Shown.** A notification "MCP server <name> was approved by your rule for <host>". The details show the rule. Configuration of rules: a list on the MCP page with host, entries and a Remove button.
- **Added from the card.** "Approve and always allow this host with this entry" (or "with no credential"), only when the definition can match a rule. It needs the store unlocked; it saves the rule and approves in one request with the hash.
- **For the app only.** `gateway.rules`, `gateway.rule_remove`, and `allow: true` of `gateway.server_approve`. No agent tool and no answer mentions rules.
- **Audit.** `rule_approve_server` with server, session and rule id, `rule_add`, `rule_remove`. No value and no entry name.

### 5.6 Contracts that several phases share (after the first review)
**Deadlines.** A tab session keeps today's. For a background agent the sidecar waits up to 2 hours for the broker, and Pi's time for one
tool call becomes 7,200 seconds: 50 minutes of waiting and the 60 minutes that `run_with_secrets` may take. A broken connection to the
broker is a typed transport error and never falls back to a local answer.

**A held call** has one owner in the daemon (`background/waits.rs`), by agent and turn. Its state goes once from `held` to `sent`, `cancelled` or
`expired`, by one compare-and-set. Stop, close, the end of the engine and a caller that disconnects cancel it. After `sent` nothing repeats it.

**Shown state.** Waits belong to the manager and lie over the state of the engine: ended with an error, then restarting, then waiting (a question of the
engine, a group request, the store), then what the engine says. An event of the engine cannot clear a wait. Several waits: the oldest is shown, the
number of the rest beside it.

**What waits for the store**

| Operation of a background agent | Locked store |
|---|---|
| `gw.run`, `gw.client_run` with a server that needs a credential | waits |
| `gw.describe`, `gw.search`, `mcp_list_servers` | need no store, answer at once |
| describe inside a gateway | waits |
| search inside gateways | does not wait: the server is in `missing` with "the Password Store is locked" |
| `ssh_open`, `ssh_run`, `ssh_scp`, `ssh_session_open`, `ssh_send` with a stored value | waits |
| `http_request`, `run_with_secrets`, `run_operation` | waits, unless a handed copy serves it |
| `list_secrets`, `add_secret`, `update_secret`, `get_secret` | waits |
| `mcp_add_server`, `mcp_update_server` that name an entry | waits |
| any of these from a tab, and app methods such as `gateway.tool_test` | today's error at once |

The refusal is a type made where the store is asked (`Refused::Locked`), carried to the holder beside today's text. Missing store, missing entry, expired list and
any failure after sending are other values and never wait. `handed.rs` keeps its rules; only its error gets the type.

**Restart with new tools.** 1. Save the groups. 2. Answer the call: "Attached. Muya restarts you with these tools; end your turn." 3. Wait for the other
Muya calls of this agent, at most 60 seconds; if one still runs, wait for the end of the turn instead and cut nothing off. 4. Stop the turn as the Stop
button does. 5. Attach and send as `send_to_background_agent` does today. If the new start fails, the agent is closed with that reason and its
conversation is kept. The owner is told only the last state.

**The asking tool** is there from phase 6 on for every background agent, also with `tools: []`, so each engine starts with Muya's sidecar. "No tools" in AC 1 and 2
means no tool of a group.

**Search.** `limit` counts. With room, each server that answered has one place, by server name; the rest by rank; local hits win a tie. All of it, with the start of cold
servers and the model that ranks, ends 5 seconds after the call; the ranking model runs beside the search and only for local hits. One server gives at
most 20 hits and 64 KiB, the whole answer at most 256 KiB: schemas are left out first, then hits, and `truncated: true` says so. `missing` tells apart no answer, locked, unreadable and left out for room.

**Cleaning** of names, descriptions and schemas from inside: known secret values are hidden (`secret_refs`), control and format characters are removed (`background::unseen`), white
space becomes one space, descriptions end at 1,000 characters. An id with any other character is dropped, not repaired. A schema above 16 KiB is left out.

**Ids.** One parser in `muya-tool-catalog` for `muya.<tool>`, `<server>.<tool>` and `<server>::<inner id>`, used by the sidecar, the broker, the guest check and the audit. Longest id: 194 bytes.
`gw.search_inside` belongs to `search_tools` in `tools::tool_of`.

**Read-only roles** and inner tools: the broker keeps what the last search or describe declared for an inner id (5 minutes, bound to the definition hash). Without it the call is refused with "search for it first".

**Locks and commits in phase 7.** Order: gateway state, then the store, as today. The address is looked up before both. Adding from the card saves the rule first, then approves; if the
second step fails, the answer is "The rule is saved, the server still waits" with the reason. An automatic approval is one save of the gateway file; events, notice and audit come after the locks.
Finding the tools comes later and its failure does not undo the approval, as with a click.

**Crews.** Defaults are read once, when a run starts, and kept in the run; the answer names what each member will get. The waiting time of an item is taken off its clock, without counting sleep twice.
After the limit the item gets one try and one turn back, is `blocked` and needs the operator. A daemon restart is handled as today.

**Texts for models.** Each phase changes the guidance (`tools::CONNECTED`), the instructions and the tool texts that it makes out of date, with a test on the text both engines get. The first 45 tools stay as they are.

## 6. Data
| Where | New | Kind |
|---|---|---|
| `agent-config.json` | `defaultTools` | optional |
| `background-agents.json` | `usedServers`, `toolAsks`, `refusedGroups`, `noTools` | optional |
| crew definitions | `tools` may be absent | optional |
| gateway servers file | `searchInside`; `addedBy.rule`, `addedBy.boundEntries` | optional |
| `gateway-tool-policies.json` | `inner: {server: {id: "on"/"ask"/"off"}}` | optional |
| Password Store | `mcp_rules` | optional, left out while empty |

What a 5.0.32 that reads and saves these files does: the Password Store keeps `mcp_rules` as an unknown field. The gateway servers file loses
`searchInside`, `rule` and `boundEntries` (search is off, servers stay approved, entries are no longer bound). The policy file loses inner
rules, together with the search they belong to. `agent-config.json` and the records lose the new fields: defaults are asked again, agents
stay as they are. After such a loss nothing reaches further than before.

## 10. Phases and what they deliver
3, 4, 5, 6, 7 as in §5, in this order. 6 uses the holding of 5 and the card of 1. Each is one commit or more, usable without the later ones.

## 11. Acceptance criteria
| AC | Phase | Passes when |
|---|---|---|
| 1 | 3 | With no `defaultTools`, a start without `tools` attaches nothing, and `attached.tools` is empty |
| 2 | 3 | With `["mcp"]`, a start without `tools` by the form, `start_background_agent`, `muya_agent` and a crew member has `search_tools`; one with `[]` has no tool of a group |
| 3 | 3 | `defaultTools: ["ssh","all","mcp"]` in the file gives `mcp` only |
| 4 | 3 | An agent with a `secrets` list gets no default |
| 5 | 3 | A planner with the defaults is refused a tool without `readOnlyHint: true`, and any outer run tool |
| 6 | 3 | After a call to a server the agent's view names that server; before it does not |
| 7 | 3 | The row on the Agents page is there until it is answered, and not after a restart |
| 8 | 4 | With the switch off, no request reaches the inner search |
| 9 | 4 | With it on, `search_tools` returns `<server>::<id>` and `run_tool` and `describe_tool` take it |
| 10 | 4 | A server that hangs costs at most 5 seconds in all and is named in `missing` |
| 11 | 4 | Every line of the policy table, by inner id and by the outer run tool, also with other letter case |
| 12 | 4 | A description with control characters, a secret value or 100 KB arrives cleaned and cut |
| 13 | 4 | Changing the definition turns the switch off |
| 14 | 5 | A held call is sent exactly once after the unlock, and the conversation id is the same |
| 15 | 5 | Three waiting agents cause one notification |
| 16 | 5 | Stop while waiting: nothing is sent after the unlock |
| 17 | 5 | At the limit the agent is failed with the reason; a crew item has lost no try |
| 18 | 5 | A call that failed after it was sent is not repeated |
| 19 | 6 | A group outside the defaults attaches only after the operator's yes, and the agent then uses it in the same conversation |
| 20 | 6 | `all`, `bridge`, single names, a fourth ask and a refused group are refused without a question |
| 21 | 6 | `secrets` and `sessions` are refused at once for an agent with a `secrets` list |
| 22 | 7 | Matching host, port and entry: approved, enabled, with notice and rule id |
| 23 | 7 | Stays pending: other host or port, suffix host, trailing dot, other or additional entry, OAuth, local program, rule removed between add and approval, store locked after the add. Refused as today, with no record: plain http outside this Mac, user info in the URL, store locked before the add. The matcher itself, given such a definition directly, says no to all of them. Upper case letters in the host are the same host |
| 24 | 7 | An entry that was renamed, so that its label leads to another id: nothing is sent and the server is pending |
| 25 | 7 | Rules cannot be read or changed by any caller but the app, and no file outside the store holds one |
| 26 | 4, 6, 7 | Negative controls, each alone: the inner lookup for the outer run tool (AC 11 fails), the refusal memory of a group (AC 20 fails), the port, the entry and the extra-field comparison of the matcher (AC 23 fails), the binding check (AC 24 fails) |
| 27 | 5 | Unlock and Stop at the same time, two unlocks, a caller that went away, an unlock right before the limit: the downstream server counts zero or one call, never two |
| 28 | 5 | A run and an inner describe that were held for longer than 115 seconds deliver their result to the engine |
| 29 | 6 | An agent without any group can ask, on both engines; a Stop at each step of the restart leaves a closed or idle agent with its conversation |
| 30 | 7 | Approve, remove and lock at the same time end within 5 seconds |
| 31 | 5 | With one turn of the run left, an item that waited to the limit has its try and its turn back and is marked as needing the operator |

## 12. Risks
| Risk | Answer | Owner |
|---|---|---|
| The outer run tool as a way around an inner rule | One check for both ways, unknown ids ask | reviewer agent |
| An agent renames entries to change what a server receives | Binding by id at each fetch | reviewer agent |
| A held call is sent twice | Typed refusal, one owner of the request, tests that count | reviewer agent |
| An engine gives up on a long call | Limit below Pi's 60 minutes; test with the real engines | implementer |
| A default widens agents silently | Absent is none; asked once | reviewer agent |

### 12.5 Failure modes
Daemon restart while holding: the call is gone and the agent is interrupted, as with any work today. App closed: the notification waits, the limit counts. A nested gateway that changes its tools: the pair is recognised again at each `tools/list`.

## 13. Edge cases
Two servers with the same inner id: two hits, the server name tells them apart. An inner id that holds `::`: split at the first. A search without words: today's answer, nothing is sent to a server. A rule for an IPv6 address: compared in its normal form.

## 15. Out of scope
Rules per tool, sharing rules between Macs, search inside servers of the second level.

### 15.5 Decisions
| Decision | Refused options |
|---|---|
| Hold the call in the broker (5, 6) | End the turn and send a message (the model may ignore it); kill and resume (cuts other tools off); a retry by the model (that is today); a queue on disk (would keep arguments); polling by the agent (tokens) |
| `::` for inner ids | A second dot (names may hold dots); a slash (ids hold slashes); a new argument (agents forget it); generated numbers (mean nothing after a restart); full copy of the inner list into the index (some have thousands) |
| Rules in the sealed store | A file with 0600 (same user can write it); the Keychain (asks again after each update); a signed file (the key would be readable by the user); the app's settings (same); memory only (lost at a restart) |
| Restart to attach a group | `tools/list_changed` (Pi does not follow it); all tools listed and refused (tokens, confusing); run through `run_tool` (goes around permission rules by name); a second sidecar (same limit); only at the next message (needs the operator) |
| Ask on the Agents page | On by default (widens silently); a dialog at the update (in the way); only in the settings (nobody finds it); a note in the changelog (nobody reads it); ask at each start (tiring) |

## 16.5 Ten years
No new dependency. All new fields are optional, so older files are read. Pair recognition is one table to extend. Rules follow the store's own format and backup.

## 16.7 Golden path
The operator turns the default on, connects a nested gateway and switches the search on. An agent without `tools` answers a question from it with one search and one run. The store locks; the next call waits, one notification comes, and after the unlock the answer arrives.

## 17. Open question
Does removing a rule also switch off the servers it approved? Asked of the operator. Until then: Remove asks each time, with the servers named and the choice not ticked.

### 17.5 Assumptions
| Assumption | Wrong when |
|---|---|
| Claude waits an hour for a tool | the real engine ends the call sooner: then its own limit is raised in its settings, or 50 minutes is lowered for it |
| Nested gateways answer JSON | a common one answers prose: then its reader is added |
