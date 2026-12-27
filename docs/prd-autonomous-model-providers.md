# PRD — Agents add model providers on their own (Muya 5)

**Status:** v0.4, approved for implementation
**Owner:** operator (product intent, §1.5) · `software-architect` (technical decisions, §15.5)
**Drafted with:** claude-opus-5-6
**Extends:** `docs/prd-agent-model-providers.md` ("the provider PRD"); what it changes there is listed in §2.5
**Depends on:** `docs/SYSTEM.md` §15.1, §15.2, §15.8, §15.9
**Base:** Muya 5.0.28 (`59d8f1c`). `path:line` cites are lines at that commit.
**Target release:** 5.0.29

**Words.** *Entry*: a secret in the Password Store, known to agents by name only. *Check*: a short live test of a provider (the server answers, the model answers, the model calls a tool). *Tab agent*: Claude Code, Codex or opencode in a Muya tab. *Background agent*: an agent Muya runs itself. Other words as in the provider PRD.

## 0. Review log

| Round | Date | Reviewer | Result |
|---|---|---|---|
| 1 | 2026-12-25 | Mythos (attack paths) | 1 P0, 7 P1, 6 P2: wrong precondition for entries, setting in a file agents can write, idle lock, one test slot |
| 1 | 2026-12-25 | `software-architect` | NO-GO, 54/100, 6 P0: contracts, protection list, amendments, private name |
| 1 | 2026-12-25 | operator | Adds the rule about handing entries on (§1.5) |
| 2 | 2026-12-25 | Mythos | 3 P0: tabs opened by an agent, adding over the idle lock, no masking while locked; 5 P1, 3 P2 |
| 3 | 2026-12-25 | `software-architect` | GO, 89/100, no P0; 4 P1 adopted: owner of crew members, waiting keys, tools beside a list, two meanings of Keep |
| 3 | 2026-12-25 | Mythos | BUILD, no P0; 4 P1 adopted: servers of a list, crew members, waiting key, local servers |
| 2 | 2026-12-25 | `software-architect` | NO-GO, 76/100, 1 P0: adding over the idle lock; 8 P1, 3 P2 |

## 1. Goal

An agent that needs another model gets it working without the operator at the screen: it names the server and an entry of the Password Store, Muya takes the key, proves that the model works, and only then offers it. The agent never sees the key. The same check protects the operator's own Save.

## 1.5 Intent lock (2026-12-25, from the operator's messages)

- **Actors:** the *main session* (an agent in a Claude Code, Codex or opencode tab), the background agents it starts, the members of a crew it runs, and the operator in the app.
- **Success:** an agent adds a model by itself and it works. A key the operator types into the main session's chat with "add this" can be added by that session. An entry the main session hands to a background agent can be used by that agent; one handed to a crew can be used by its members, not only by the planner. The operator can use an entry in the form.
- **Failure:** a provider that does not work is stored as if it did; an agent is shown a password it was only given by name; an agent uses an entry nobody gave it; "Copy from Password Store" does nothing.
- **Purpose:** autonomous operation.
- **Out of scope:** changing or removing providers by agents, choosing the default model by agents, OAuth sign-ins, import by agents.

The lock is closed.

## 2. Non-goals and protection

Provider-specific sign-in flows. Limits per entry for tab agents (would change `http_request`, `run_with_secrets` and SSH for them; own PRD).

**Do not touch.** The vault file format apart from one optional field (§6) · the rules of `Providers::apply` · the key-form filter, apart from the argument `secret` · what a tab agent can do with `http_request`, `run_with_secrets`, `get_secret` and SSH · the shapes of existing `background.config.*` methods (additions only) · the model proxy, `gate.js`, the sandbox · default model and roles · classic `src-tauri/` · no name or address of a company in code, tests or documents.

**Existing tests that may change.** The `ac44` tests (narrowed to groups, "all", read-only and detached), the RPC method list, the catalog and `tools-list` goldens for the tools of §7.1 and §7.6, the 401 sentence. Every other assertion stays.

## 2.5 What changes in the provider PRD

| There | Old | New |
|---|---|---|
| §1.5, §7.2, D12 | An agent only proposes, without a key | In mode `ask` it proposes and may name an entry; in mode `add` it adds |
| §7.2, §9, AC-44 | No background agent may propose | One that was given entries may (§7.2); groups and "all" still give nothing |
| §7.1 | `keyFrom` comes from the app only | or from `muyad` itself, for `secret` |
| §7.4 | A test runs only on the operator's click; Save does not depend on it | §7.3, §7.4 here; 401 and 403 have the sentence of §7.5 |
| §7.4 | 60 s for each check, "No answer within 60 seconds." | 30 s for each request, 45 s in all, "No answer in time." for `check` and adding; `test` as it is |
| §6 | A provider an agent names is `pending` first | It can be `ready` at once in mode `add` |
| §9, §7.1 | The audit holds no address and no entry | Lines of an attempt hold entry name, scheme, host and port |
| AC-41, AC-45, AC-46, §12.5 | Proposal only; "key was rejected" | As §7.1 and §7.5 here. `docs/SYSTEM.md` §15.9 is updated with it |
| §9 threat row | The review never fills in a stored key | It shows the entry the agent named, below the address |

## 3. Context (as built)

- `model_provider_propose` stores a proposal and contacts nothing; the operator types the key and approves (`native/crates/muya-core/src/background/providers_agent.rs:187`).
- Background agents are refused both provider tools at attaching, at the call, in the sidecar and by the need for a tab (`native/crates/muya-core/src/background/tools.rs:140`).
- Every member of a crew is started at one place with the tools of its member (`native/crates/muya-core/src/background/crew_run.rs:775`).
- A verified tab agent can already send any entry to any https host with `http_request`: the value is filled in by `muyad` and masked in the answer (`native/crates/muya-core/src/broker.rs:1469`). A background agent can do so when `http_request` is attached to it, and then with **every** entry; `list_secrets` alone gives names, not use. A tab agent can also write a value to a file with `run_with_secrets` (`native/crates/muya-core/src/broker.rs:1336`): "never sees" means that no Muya tool shows it, not that it is out of reach. What is new is that the use **lasts**, and that **work of other agents** could go to that server.
- Save does not look at the test (`native/app/Sources/App/ProviderForm.swift:381`). A provider with a wrong path was saved as `ready`, and an agent then ended with 401.
- With a locked store "Copy from Password Store" shows one line at the far end of the form and offers no unlock there (`native/app/Sources/App/ProviderForm.swift:43`). Reproduced in the real app on 2026-12-25.
- An idle lock comes after 15 minutes without input; a provider without "Keep usable" cannot start new agents then (provider PRD §9).

## 3.5 Industry context and options

Credential brokers for agents converge on one pattern: the agent names a credential, a process outside its reach adds it, and the credential is bound to a destination. The open risks named there are an approved host that echoes the secret, and long-lived scope.

- [Claude Code, securely deploying agents](https://code.claude.com/docs/en/agent-sdk/secure-deployment): credentials stay outside the agent's boundary and are injected by a proxy with an allowlist of hosts.
- [OWASP LLM06:2025 Excessive Agency](https://owasp.org/www-project-top-10-for-large-language-model-applications/2_0_vulns/LLM06_ExcessiveAgency.html): limit functionality, permissions and autonomy; a person decides about high-impact actions.
- [Credential-injecting egress proxies](https://zylos.ai/research/2026-12-17-credential-injecting-egress-proxies-sandboxed-ai-agents/): bindings live beyond the agent's reach; an approved host can still echo a secret.
- [Approval laundering in coding-agent harnesses](https://arxiv.org/pdf/2609.38983): an approval must be bound to what is executed.
- Adoption: open-source brokers of this kind ([AgentCordon](https://github.com/agentcordon/agentcordon), [Infisical Agent Vault](https://infisical.com/blog/agent-vault-the-open-source-credential-proxy-and-vault-for-agents)). Standard: no formal one for local agent credential brokers; OWASP is the nearest. (Search excerpts read, not every full page.)

| Option | Verdict |
|---|---|
| A. A standing decision of the operator ("on their own"), then agents add by naming an entry; stored only after a passed check | **Chosen.** One human decision, made for the class of action, revocable at once |
| B. Only proposals, with the entry filled in; the operator clicks once each time | Kept as the setting "Ask me". Alone it fails the intent: nothing happens while the operator is away |
| C. A list of allowed hosts per entry | Stronger, and useless while `http_request` sends the same entry anywhere. Belongs to a PRD about entry permissions. Recorded as the next step |
| D. Agents get a one-time token from the operator | The operator must be there each time; same as B |
| E. Always allowed, no setting | A new lasting use of secrets would start with an update, without a decision |
| G. A list of entries the operator picks once, for all agents | Rejected: the operator wants the main session to hand on what a job needs (§1.5). Handing on is narrower: per agent and per run |
| F. Agents may store providers unchecked, test later | The fault the operator reported |

## 4. User flow

1. **Once:** Agents › Configuration › "Agents may add model providers": *Ask me* (default) or *On their own*.
2. **Main session:** it names an entry it knows. For a key typed into its chat it first stores it with `add_secret`, then names it; the key is never an argument of the provider tool.
3. **Handing on:** `start_background_agent`, `muya_agent`, `send_to_background_agent` and `run_crew` take `secrets`: names of entries. The agent, or every member of the run that may change something, can use exactly those.
4. *On their own:* `muyad` checks the server with the entry's value. Without `models` it answers with the server's list and stores nothing. After a passed check the provider is stored and ready. After a failed one nothing is stored and the answer says what failed.
5. The operator is told of every attempt that reached a server. The row says who added the provider; until the operator presses *Use for all agents*, only the session that added it and what it starts can use it.
6. *Ask me:* the proposal waits with the entry already chosen. Nothing is contacted before the operator approves.

**The form.** "Copy from Password Store" on a locked store asks for the unlock, then shows the list. Save and Approve check first; a failure says why and offers "Save switched off".

## 4.5 Use cases

1. **"Add this" in the chat.** The operator pastes a key and an address. The session stores the key, calls the tool, corrects a wrong path from the answer, and reports that the model is ready. The key stays in that chat's history; the tool text tells the agent to say so.
2. **A worker.** The main session starts an agent with `secrets: ["gateway-key"]`. It adds a provider with it. Any other entry is refused by name.
3. **A crew.** `run_crew` with `secrets`: the planner plans, the workers use the entry. The right ends with the run.
4. **At night.** The store locks after 15 idle minutes. In mode *On their own* the entries handed to an agent or run stay usable for it until it ends, or the operator presses Lock or "End all model access now". A tab session needs the open store and gets the locked message.
5. **An injected instruction.** A background agent can lose only what it was given. A tab agent can lose what it can lose with `http_request` today; the attempt is told and logged with host and entry name.

## 5. Architecture

**Handed entries.** One keeper in `muyad` holds, in memory only, for each agent id and crew run id: the ids and labels of the entries, who handed them, and in mode `add` copies of the values. Nothing of it is written to a file, so no file can be edited to gain an entry.

- *Handing* needs the open store: labels are resolved to ids there.
- *Copies* are taken at handing, and anew at every unlock (a removed entry is dropped). In mode `ask` there are none and the open store is read at each use.
- *The end:* the agent is stopped or removed, the run is in a final state, 24 hours after handing, Lock, "End all model access now", mode off, or the end of `muyad`. An agent that was closed for being idle keeps its entries within these limits. After a restart of `muyad` they have to be handed again; a use then says so. At most 64 copies in all. Copies are zeroized.
- A crew member has no list of its own: the keeper is asked for its run at each use.

**Masking.** Every answer to an agent is masked with the open store as today and, locked or not, with all copies the keeper holds.

**Adding over the idle lock.** An agent with a copy can add while the store is idle-locked. The provider's key then waits in a list of its own, not among the keys of "Keep usable". At an unlock the waiting keys are written to the vault first, then the kept keys are read again. Switching on, or an edit that changes no destination, leaves a waiting key alone; switching off, removing, Lock, "End all model access now" and the end of `muyad` drop it, and the provider shows "needs a key". A write that fails keeps it waiting. A provider added in mode `add` is stored with "Keep usable while the Password Store is locked" on; the row says so and the operator can switch it off.

`broker_providers.rs` decides who asks (tab agent or background agent) → `Providers::propose` (Ask me) or `Tester::add` (on their own): trial grant → checks → `Providers::add_checked`. The value goes from the store into the grant and the provider's vault entry inside `muyad`; it is in no request, answer, event, log or argument.

**One set of values.** The secret, destination and models that were checked are the ones stored: `add_checked` takes the trial's own secret, never reads the entry again, and refuses if the mode or the name changed, the operator pressed Lock, or, for a caller without a copy, the store is no longer open.

## 6. Data

**In the vault** (optional field): `agents_add`: true. Absent or a missing store: *Ask me*. While the store is locked the value read at the last unlock counts; before the first unlock it is *Ask me*. It is not in `agent-config.json`, because tab agents can write that file.

**`agent-config.json`**, schema 1, new optional fields. Of a provider: `addedBy` {`owner`, `session`, `at`} for one that an agent added; `shared`; `suggestedSecret` (id of the entry, only while pending). `owner` is the session id of the tab, for a background agent the `owner` of its record, for a crew member the `owner` of its run; empty means the operator started it. Top level: `agentsAddSeenAt`.

An outside edit of `shared` or `owner` can only widen use to the operator's other agents; the key stays bound to its destination by the vault.

5.0.28 keeps the vault field and ignores it; the fields of `agent-config.json` are dropped by an older Muya at its next write, and a provider becomes usable for all. No migration.

## 7. Contracts

### 7.1 `model_provider_propose`

New argument `secret`: a label or its placeholder. For a background agent it is compared with its handed labels; no store is needed for that. For a tab agent the store must be open, in both modes; an exact label is looked for, and without one the answer is `LOOKS_LIKE_A_KEY` if the text has the form of a key, else `NOT_FOUND`. The text is stored or logged only after it matched. Every other text of the arguments passes the key-form filter as today. `models` becomes optional with `secret` in mode `add`. Required: `name`, `api`, `url`.

Answers `{ok:true, status, …}`; refusals `{ok:false, error:"CODE: sentence"}`.

| `status` | Fields |
|---|---|
| `ready` | `id`, `models` as `start_background_agent` takes them |
| `choose_models` | `available[]` {`id`, `contextWindow?`}, at most 100; nothing stored |
| `failed` | `checks[]` {`check` 1 to 3, `outcome`, `text`, `status?`, `model?`}; nothing stored |
| `pending` | `id` |

Order, the first refusal wins, and nothing is contacted before step 11:

1. caller (§7.2): `UNVERIFIED_CALLER`, `FORBIDDEN`
2. key form in any text but `secret`: `LOOKS_LIKE_A_KEY`; unknown argument or wrong type: `BAD_FIELD`
3. `secret` as above: `FORBIDDEN` (not handed), `VAULT_LOCKED` (no open store and no copy), `VAULT_MISSING`, `LOOKS_LIKE_A_KEY`, `NOT_FOUND`
4. mode `ask`, or no `secret`: `propose` as today; without `models`: `BAD_FIELD`, which says to name them (§7.8); the server is not contacted for its list
5. `headerNames` present: `BAD_FIELD`, "propose it without `secret`"
6. same owner, name, destination and models as a provider an agent added: `ready` with that id if it is ready. If it needs a key, the call goes on and after passed checks gives it its key again
7. name exists: `NAME_TAKEN`; more than 4 models, 16 providers added by agents, 64 in all, or attempts used up: `LIMIT`
8. value not usable for any reason (empty, too long, a plan token): one sentence, "This entry cannot be used as a model key."
9. address: `BAD_FIELD`
10. checker busy: `LIMIT`
11. audit line of the attempt, then the checks
12. under the providers' lock, mode, name, limits and the right to the entry are looked at again: `CHANGED`, "Nothing was stored."

**What an agent is told.** Fixed sentences of Muya, the check, the HTTP status. No text, number or name from the server, except model names that pass today's rule; the list is refused as a whole if a name contains the key, plain or in the encodings of `secret_refs::redact`. `lastTest` of such a provider holds the same.

**`background_agent_models`** adds per provider `lastTest`: `passed` (checks 2 and 3 passed, 4 not failed), `failed` or `none`, and `addedByAgent`. It lists only what the caller may use. While Pi has no sign-in of its own, `pi` is `{models: [], default, note}` if one of the listed providers is `ready`, and the error of before if none is. It stays refused to background agents.

### 7.2 Who may

| Caller | Ask me | On their own |
|---|---|---|
| Tab agent, verified | proposes, may name any entry | adds with any entry |
| Background agent or crew member with `secrets` that may change something | proposes with those | adds with those |
| Background agent without `secrets`, with any group or "all"; a job of a schedule | refused | refused |
| Agent that must not change anything; detached or unverified process | refused | refused |

### 7.3 Limits of adding on their own

- https to any address allowed today; plain http only to this Mac. "Send the key without encryption" stays the operator's.
- Nothing existing is changed. Never the default model, never the model of a role.
- Use before *Use for all agents*: checked where every start of a Pi agent gets its grant (a start, the reopening of a closed agent, a crew member, a role's or the default model), on the resolved model, against the record's `owner` or, for a crew member, the `owner` of its run (`Seat.run`), never the member's own record, which is always empty. Allowed if it equals `addedBy.owner`, or if the operator started the agent in the app. A message of a tab to an agent never counts as the operator. Else: "This provider was added by another session. The operator can release it with 'Use for all agents' in Agents › Configuration." A tab that begins a new conversation is another session.
- 10 attempts in 10 minutes for one owner, 30 for all. An attempt is a call that reaches step 11.
- One check at a time. A check the operator starts cancels an agent's, which answers `LIMIT` and does not count.
- 30 s for each request and 45 s in all, less than the 60 s after which common MCP clients give up; then `failed` with "No answer in time. Name fewer models in one call." If the client gave up earlier, step 6 answers the repeated call.
- Check 2 runs for every model named, check 3 for the first. A suggested setting is applied and checked again, at most twice. Check 4 does not run here.
- Audit: `model_provider.attempt` before the first connection with caller, entry name, scheme, host and port; `model_provider.add` or `.attempt_failed` after it. Event `muya://model-provider-added` or `-attempt` with name, host and session: one notification each, equal attempts within 10 minutes as one. The page shows what was added since it was last open, because a notification can be missed (`agentsAddSeenAt`, set by `background.config.get` with `seen: true` from the open page).

### 7.4 App

- `background.config.check` (params of `test`): checks 1 to 3, 45 s in all, answers {`checkId`, `passed`, `checks[]`, `suggestedCompat?`}; cancelled by `testCancel`.
- `save` and `approve` take an optional `checkId`; its outcome becomes `lastTest` if destination, models and compat are the checked ones and it is less than 5 minutes old, else `lastTest` is dropped.
- `background.config.agentsAdd` {`on`}: app only, needs the open store. Off: no new adding from then on, held copies are forgotten, and the app offers "Also switch off the providers agents added".
  On a locked store it answers `VAULT_LOCKED`; "End all model access now" works without an unlock.
- `background.config.share` {`id`} answers `{}` or `NOT_FOUND`; it needs no open store. `get` adds `agentsAdd`, `addedBy`, `shared`.
- Save and Approve check first. Passed: saved, on. Failed: reason, and "Save switched off". No check when neither destination, key, headers, models nor compat changed, or when the provider is switched off.

### 7.5 Wording for 401 and 403

"The server refused the sign-in. The key is wrong, or the address is not the path for models." If the path is `/v1` and the answer has an `error` object, it adds: "Some gateways serve models under a longer path than /v1; look it up in the gateway's documentation."

### 7.6 Handing on

`secrets`: list of at most 16 labels, on `start_background_agent`, `muya_agent`, `run_crew`; on `send_to_background_agent` it adds to the list, as `tools` does. Only a verified tab session can give it. Refused: an unknown label (`NOT_FOUND`), a locked store (`VAULT_LOCKED`), an agent that must not change anything. In a crew such members do not get it and the others do.

It attaches `http_request` and `model_provider_propose`; `run_with_secrets` has to be attached by name.

**What a list means.** The agent can name no other entry in any tool. One function hands out values to a background caller, and every lookup goes through it with the caller; a lookup without a caller does not compile.

- Checked: placeholders in every text of a request, and the arguments that name an entry (`name` of `get_secret`, `secret` of `model_provider_propose`).
- `ssh_add_server`, `ssh_update_server`, `mcp_add_server` and `mcp_update_server` are refused: a changed address would send a stored credential elsewhere, and a local server runs outside the agent.
- `list_secrets` shows only the list. `add_secret` and `update_secret` are refused.
- `http_request` needs a handed entry in the request: it is not a way out for an agent without network.
- **Not together with a list:** "all"; `secrets`, `sessions` and `schedules` named as groups; every tool of `sessions` and `schedules` that is not marked read-only; `add_secret` and `update_secret`. With them the agent could have another session do what it may not. From `secrets`, by name: `http_request` (comes with the list), `run_with_secrets`, `get_secret`, `list_secrets`. Refused at handing and at attaching, with that reason. `run_crew` with `secrets` is refused if a member that may change something has one of them.
- `ssh`, `mcp` and `operations` can be attached beside a list. An SSH server or operation works only when the entry it uses is on the list, because which entry that is stands in a file; a CyberArk account is refused, and so is `ssh_open`, whose sign-in happens in the app. An MCP server signs in with the entry the operator connected it with; the agent gets its tools, not the entry.
- **What it does not mean:** the entry's value is not shown, but an agent decides where it is sent, so it can be read by whoever runs that server. Hand on only what the agent may use freely.

An agent with the group `secrets` and no list works as today.

### 7.7 Past conversations

A background agent cannot use `search_history` or `read_history`, and `read_session` reads only what it opened: its model may belong to any provider, all the more now.

### 7.8 Texts

- `model_provider_propose`: "Add a model provider for Pi agents, or propose one. Name the Password Store entry with its key in `secret`; never send a key itself. What happens depends on the operator's setting. If agents may add providers on their own, Muya tests the server before it stores anything, and without `models` you get the server's list to choose from. If the operator approves each one, or you name no `secret`, it is stored as a proposal, nothing is contacted or tested before the operator approves, and `models` is needed. The answer says whether it is ready, waits for the operator, or what failed. If the operator typed the key into this chat, store it with add_secret first, and tell them that it stays readable in this conversation's files, so a new key entered in the Password Store is safer."
- `models`: "The model ids to use, up to 4. Can be left out only with `secret` and where agents may add providers on their own: then you get the server's list."
- `secret`: "Name of a Password Store entry. Never the key itself."
- `secrets` (four tools): "Names of Password Store entries this agent may use, at most 16. It can name no other entry. Attached SSH servers and operations work only with these entries too."
- Answers: `ready` "Ready. Start an agent with engine pi and one of these models: …" · `choose_models` "Nothing is stored yet. Call again with up to 4 of these models: …" · `failed` "Not added. The sentence of the failed check follows." · `pending` "Proposed … (pending). The operator must approve it in Muya › Agents › Configuration and enter the key there", or "… and confirm the Password Store entry you named there" when the call named one; it says nothing else about the key.
- Refused without `models` where the operator approves: "BAD_FIELD: "models" needs at least one model id. The operator approves model providers here, so Muya does not contact the server first and has no list to choose from: name the ids to use in `models`." Without `secret` where agents add on their own the reason is "Without `secret` this is only a proposal to the operator". The app's form keeps its own sentence.

## 8. Frontend

Row "Agents may add model providers" with a select in the block "Model providers". Helper: "They use an entry of the Password Store by its name. Muya tests the model before it is added and tells you. Entries handed to a background agent stay usable for it for up to a day while the store locks itself; Lock ends that at once." A provider an agent added shows "Added by docs tab, only for that session" and the button *Use for all agents*. The review shows the address first, then "Key: entry gateway-key, chosen by the agent"; the entry is not chosen in advance when the address is on this Mac. An agent's card and a crew run show the names of the entries they were given. Errors about the key stand at the key.

## 9. Security

- **Trust boundary:** the mode is changed only by the app and lives in the vault.
- **Injection:** §4.5 no. 5. A foreign model server receives the work and directs the tool calls of the agent that uses it; that is why use is limited until *Use for all agents*.
- **Secrets:** §5, §7.1, §7.6. An echo of the key by a server in a normal answer is not filtered during a run (risk R7, as for the operator's own providers).
- **Lock:** Lock ends all held copies at once; the idle lock leaves only handed copies and the keys of providers with "Keep usable", in the limits of §5.
- **Not covered:** a background Claude agent can read files of this user, so also the history file of a chat in which a key was typed (R8). This is so today.

## 10. Phases

Three phases in order; each ends with its criteria met.

## Phase 1 — adding

§7.1 to §7.5, §7.7, §7.8, the vault field, sidecar and catalog. Acceptance criteria: AC-1, AC-2, AC-3, AC-4, AC-5, AC-6, AC-7, AC-8, AC-12, AC-13, AC-15, AC-16, AC-17, AC-18, AC-19, AC-26

## Phase 1b — handing on

The keeper of §5, §7.6, ownership; needs Phase 1. Acceptance criteria: AC-9, AC-10, AC-11, AC-14, AC-27, AC-28

## Phase 2 — app

§4 form, §8. Acceptance criteria: AC-20, AC-21, AC-22, AC-23

## Phase 3 — live

The whole path with the real apps, and the skill text. Acceptance criteria: AC-24, AC-25

## 11. Acceptance criteria

With the fake server and resolver of the provider PRD §11.1.

1. **AC-1:** Mode `ask`: a call with `secret` stores a `pending` proposal; the fake server gets no connection until Approve.
2. **AC-2:** Mode `add`, through the sidecar: a tab agent's call with a valid entry and model answers `ready`; the provider is on, `lastTest` is passed, and the fake server saw the entry's value.
3. **AC-3:** The value occurs in none of these, also when the server repeats it in an error, a header or a model name, and also for `http_request` while the store is idle-locked: broker answers, events, audit folder, debug log, `agent-config.json`, agent and crew records, any other file under the throwaway home except the vault.
4. **AC-4:** A failed check leaves no provider and no vault entry, and the answer names the failed check and holds no server text.
5. **AC-5:** Without `models` in mode `add` the answer is `choose_models` with the server's names; nothing is stored.
6. **AC-6:** Existing name, `http://` to another host, `headerNames`, unknown entry, plan token in the entry, 5 models: refused with the code of §7.1, no connection.
7. **AC-7:** Default model and models of roles are the same before and after.
8. **AC-8:** The 11th attempt within 10 minutes and the 17th provider added by agents are refused.
9. **AC-9:** Background agent with `secrets:["a"]`: it adds with `a`; `b` is refused in every tool and argument of §7.6; with groups or "all" and no list, or read-only, the provider tool is refused.
10. **AC-10:** Crew: a run with `secrets:["a"]` lets a worker use `a`; the read-only planner cannot; after the run nobody can.
11. **AC-11:** Mode `add`, after an idle lock: a background agent adds a provider with its handed entry and an agent started with it answers; at the next unlock the key is in the vault. After Lock, "End all model access", its stop, 24 hours or mode off it cannot. After a Lock or a restart before that unlock the provider needs a key and the vault has no entry; the same call adds it again. Mode `ask`: after an idle lock it cannot.
12. **AC-12:** During a check: operator's Lock, mode switched off, or the name taken each store nothing and answer `CHANGED` or `VAULT_LOCKED`.
13. **AC-13:** Writing `agentsAdd` or `agents_add` into `agent-config.json` and restarting leaves the mode `ask`; the RPC is refused over the broker.
14. **AC-14:** Before *Use for all agents*, a start, a reopening and a crew member of another session are refused, those of the owner and of the operator work; after *Use for all agents* all work.
15. **AC-15:** Two calls at once: one runs, one gets `LIMIT`; the operator's check cancels the agent's. A repeated call after success answers `ready` with the same id and no connection.
16. **AC-16:** A server that never answers ends the call in at most 55 s with `failed`.
17. **AC-17:** Every attempt that connects has the audit line with entry name and host before the connection, and one event.
18. **AC-18:** A 401 gives the sentence of §7.5; a 401 with an `error` object on `/v1` also the second one. No background agent reads past conversations or a session it did not open.
19. **AC-19:** Files of 5.0.28 are read, and the 5.0.28 record types read files of this version. Each rule of §7.2, §7.6, AC-3, AC-6, AC-12 and AC-13 has a test that fails when the rule is taken out.
20. **AC-20:** "Copy from Password Store" on a locked store shows the unlock sheet and then the list, in the form and in the review.
21. **AC-21:** Save and Approve with a failing check store nothing and show the reason; "Save switched off" stores it off; with a passing check it is stored with `lastTest`.
22. **AC-22:** A rename makes no request to the server.
23. **AC-23:** The mode is on the page and survives a restart; a provider an agent added shows by whom and has *Use for all agents*; the steps of `verify-agent-configuration.sh` for it pass in dark and light.
24. **AC-24:** In the real dev app a call through the sidecar from a tab's process returns `ready`, and a background agent started with the returned model (stand-in Pi) ends with the fake server's text.
25. **AC-25:** In the same stack `add_secret` followed by the provider call answers `ready`, and a crew run with `secrets` ends with a provider added by a worker.
26. **AC-26:** One of two named models failing gives `failed` with that `model`. A `checkId` older than 5 minutes or of another destination leaves no `lastTest`. Equal attempts within 10 minutes give one event. `background_agent_models` leaves out what the caller may not use.
27. **AC-27:** `list_secrets` shows only handed entries; `send_to_background_agent` adds one; a 17th label, an unknown label, and a list together with "all", the groups `secrets`, `sessions` or `schedules`, a writing tool of the last two, `add_secret` or `update_secret` are refused, also for a member of a crew; `run_with_secrets` by name is accepted; adding or changing a server is refused; `http_request` without a handed entry is refused.
28. **AC-28:** No list of entries is read from a file: after a restart an agent or run that had one has none, and the use says that the entries have to be handed again.

## 12. Risks

| ID | Risk | Severity | Likelihood | Mitigation | Owner |
|---|---|---|---|---|---|
| R1 | An injected agent sends a key to a foreign host | HIGH | MEDIUM in mode `add` | Background agents: only handed entries. All: off by default, limits, told and logged with host and entry | `software-architect` |
| R2 | A foreign server gets the work and directs the tool calls of an agent | HIGH | LOW | Use limited to the owner until *Use for all agents*; never a default | `software-architect` |
| R3 | A server echoes the key to the agent during the check | HIGH | LOW | Fixed sentences, name filter (AC-3) | `mcp-developer` |
| R4 | Handed keys stay in memory over an idle lock | MEDIUM | MEDIUM | Only in mode `add`, only named entries, at most a day; Lock clears them | `backend-developer` |
| R5 | The check blocks Save when the server is down | LOW | MEDIUM | "Save switched off" | `frontend-developer` |
| R6 | The tool call outlives the client's limit | MEDIUM | LOW | 45 s; the repeated call gets the result | `mcp-developer` |
| R7 | A server repeats the key in a normal answer of a run | MEDIUM | LOW | As in the provider PRD R12; the run could use the key anyway | `software-architect` |
| R8 | A key typed into a chat stays in its history | MEDIUM | HIGH | The operator's choice; background agents could read that file; the tool text has the agent say so and suggest a new key | `mcp-developer` |

## 12.5 Failure modes

| Failure | Result | Recovery |
|---|---|---|
| `muyad` ends during a check | nothing stored | call again |
| Vault write works, file write fails | the vault entry is taken back (as `save` today) | call again |
| Server fails later | starts fail with the server's status, `lastTest` stays | Test on the page |
| The entry is changed or removed later | the provider keeps its copy | Edit the provider; as `keyFrom` today |

## 13. Edge cases

Two calls with the same name at once: one check runs, the second is refused as busy. Store missing: as locked, with its own text. The entry's name is ambiguous: names are unique in the store. The model list is empty: `failed` with "Type the model names". A provider an agent added that the operator edits counts as shared. A proposal lapses after 7 days, as today. At 16 providers the answer says so and the operator is told once.

## 14. Budget

At most 45 s and about 20 small requests per attempt; no polling; no work while idle.

## 15. Out of scope

Editing by agents, per-entry host lists, header values from entries.

## 15.5 Decision log

| # | Decision | Rejected | Why |
|---|---|---|---|
| E1 | A standing setting, default *Ask me* | §3.5 B to F | The intent is unattended work, and the first lasting use needs a person |
| E2 | Extend `model_provider_propose` | A second tool: two tools that differ by a setting the agent cannot see | One call, the answer says what happened |
| E3 | Check first, store after | Store switched off and test: leaves rubbish of failed attempts | Nothing unproven exists |
| E4 | Amends D12: a proposal may name an entry | Keep typing the key: agents know the name anyway, and `http_request` takes it | The review still shows the address first |
| E5 | Entries are handed on by name, per agent and per run | By tool group: gives every entry, and running agents with "all" would gain the provider tool silently | The operator's rule in §1.5; least privilege |
| E6 | Handed entries survive the idle lock in mode `add` only | Always: weakens the lock without a decision. Never: agents stop 15 minutes after the operator leaves | Unattended work is the purpose |
| E7 | The app runs the check before Save | Inside `save`: blocks edits while a server is down and changes the contract | The app decides, the daemon keeps one rule |
| E8 | The mode lives in the vault | In the settings file: an agent in a tab could switch it on | Mythos, round 1 |
| E9 | A key from the chat goes through `add_secret` | A key argument in the provider tool: keys would land in more logs and in the arguments of any agent | One place takes values |
| E10 | The keeper holds lists in memory only | In the records: a background agent that may change files could edit them. In the vault: not writable while locked | A restart of `muyad` costs a new handing |
| E11 | A list excludes the tools that act through other sessions | Follow every tab an agent opens: a process there is no descendant of the agent, so each new way needs a new rule | Simple to state and to test |

## 16.5 Ten years

No new dependency, port, key or certificate. Fields are optional both ways (AC-19). Provider formats are those of the provider PRD. The vendor hint of §7.5 is a text: when it is outdated it misleads nobody who does not use that error form. Rotation of a key: edit the provider. Handover: this file and the audit lines.

## 16.7 Golden path

Unlock → set *On their own* → in a tab call the tool without models → choose → call again → `ready` → start a Pi worker with that model → it answers → the page shows "Added by". Then Lock → adding is refused. A crew run with `secrets` does the same through a worker.

## 17. Open questions

None.

## 17.5 Assumptions

| ID | Assumption | Why | Wrong when | Risk |
|---|---|---|---|---|
| AS1 | One click for the mode is acceptable | A lasting use of secrets must not start by an update | The operator wants it on from the start | R1 |
| AS2 | A tab session needs the open store; only handed entries outlive the idle lock | A tab session lives without end | The operator wants a tab to add models at night by itself | R4 |
| AS3 | Jobs of a schedule use shared providers and hand on nothing | Nobody is there to hand an entry | The operator wants a schedule to hand entries | R1 |
