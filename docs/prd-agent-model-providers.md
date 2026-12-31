# PRD — Model providers for background agents (Muya 5)

**Status:** v0.6, approved in review (96/100, P0 = 0). Phase 1 waits for its entry condition (§10)
**Owner:** operator (product intent, §1.5) · `software-architect` (technical decisions, §15.5)
**Implementer:** Claude Code via `prd-run` (`backend-developer` for the daemon, `frontend-developer` for the page, `mcp-developer` for the tools, `qa-eval-developer` for the live checks)
**Drafted with:** claude-opus-5-6
**Depends on:** `docs/SYSTEM.md` §15.1, §15.8 and §15.9 (§15.9 is added with this PRD), `docs/prd-background-agents.md`, `docs/prd-default-agents.md`, `docs/prd-agent-add-mcp.md`
**Base:** Muya 5.0.26 (`09f0462`). Every `path:line` below is a line at that commit.
**Target release:** the Muya 5 releases after 5.0.26, one phase per release or several together
**Production-readiness state:** Checklist complete (§16), `prd-review` approved after round 4

**Words used here.** *Provider*: one model server Muya can use, with its address, key and models. *Custom provider*: a provider the operator added, as opposed to the ChatGPT sign-in Pi already has. *Run*: one process of a background agent, from start to close. *Operator*: the person using Muya. *Tab agent*: Claude Code, Codex or opencode in a Muya terminal tab.

---

## 0. Review log

| Round | Date | Score | Result | P0 | P1 | P2 |
|---|---|---|---|---|---|---|
| 1 | 2026-12-24 | 66/100 | CHANGES REQUESTED | 8 | 30, some reported by two reviewers | 13 |
| 2 | 2026-12-24 | 82/100 | CHANGES REQUESTED | 4 | 15 | 7 |
| 3 | 2026-12-24 | 88/100 | CHANGES REQUESTED | 1 | 4 | 4 |
| 4 | 2026-12-24 | 92/100 | CHANGES REQUESTED | 1 | 2 | 1 |

**P0 of round 1** (one line each in `docs/prd-verify/agent-model-providers-p0-round-1.txt`)

| ID | Title | Status | Closed by |
|---|---|---|---|
| DA1 | Automatic roles could move to Claude with a custom model | reopened in round 2 as S2-2, answered there | §7.7, D11, D18, AC-22, AC-50 |
| S1 | A key exported in the login shell reached Pi | closed | §7.6, D20, AC-52 |
| S2 | "No change without the operator" was wider than the design | reopened in round 2 as S2-1, answered there | §1.5, §9, D15, AC-4, AC-53 |
| S3 | The seal key rested on an unregistered assumption | void | Seals removed (D15) |
| S4 | A run token was usable from other processes; socket option not weighed | closed | Token removed, socket adopted (D2, AC-5, AC-61) |
| I1 | AC-23 contradicted the planned changes | closed | §7.6, §7.7, AC-23, AC-60 |
| I2 | Seal bytes undefined, `approval` field missing | closed | Seals removed; `approval` and the compared fields defined in §6 |
| I3 | An operator-only criterion stalled the phases | closed | Release gate RG-1 in §10 |

**Not adopted, or adopted with another reason**

| Finding | Answer |
|---|---|
| Any write by classic Muya 4 drops the keys | Partly wrong: classic built from this tree uses the same vault code (`src-tauri/src/credstore.rs` re-exports `muya_core::credstore`). The risk is an installed build that is older than the new map. R9 says so |
| Readiness closures must change | Not needed: the manager settles a custom model before it asks for readiness (§7.7) |
| Seal role settings and agent records too | Not adopted: seals are gone, the limit of protection is stated (§9) |
| Seal version, replay of an old file | Void with the seals |
| Drop the import phase | Not adopted: the operator asked for all three ways |

**P0 of round 2** (one line each in `docs/prd-verify/agent-model-providers-p0-round-2.txt`)

| ID | Title | Status | Closed by |
|---|---|---|---|
| S2-1 | A statement in §9 was broader than its evidence | closed by an entry condition and narrower text | §9, §10, D15, AS11, AC-53 |
| S2-2 | A role's saved built-in model could override a custom default | closed, except for the lost default: R3-1 | §7.7, D18, AC-22, AC-67 |
| S2-3 | Project settings could redirect the Claude sign-in from the user's settings | closed: the two cannot be combined | §7.9, D10, AC-63 |
| I2-1 | The new folder rule collided with the test harnesses | closed | §9, AC-23, AC-36, AC-53 |

**Round 2, not adopted or void**

| Finding | Answer |
|---|---|
| Trigger, contract and criteria of the loopback fallback (three P1) | Void: the fallback is removed (§10) |
| Keep the sign-in fields together with project rules, protected by `CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST` | Not adopted: its effect was not tested, so nothing rests on it. The two cannot be combined (§7.9) |
| A scripted mode to protect changes in `gate.js` | The mode is added; the reason is gone, because this PRD no longer changes `gate.js` |

**Changed beyond the findings of round 2:** the transport is an own Pi extension file, so `gate.js` stays untouched. The loopback fallback of v0.2 is gone, with its contract; a failure of the socket is now a decision for a PRD revision (§10).

**Round 3** (P0 in `docs/prd-verify/agent-model-providers-p0-round-3.txt`)

| ID | Severity | Finding | Answer |
|---|---|---|---|
| R3-1 | P0 | One row of the model table did not cover an unknown default | adopted: `lost` is its own value, row 11 refuses (§7.7, §12.5, §13, AC-22) |
| R3-2 | P1 | A start without a role follows other rules today | adopted (§5, §7.7, AC-22) |
| R3-3 | P1 | A changed address could be approved without the key | adopted: checked by `muyad` (§6, §7.1, §8, AC-31, AC-69) |
| R3-4 | P1 | The stand-in Pi could not run three criteria | adopted (§11.1, AC-5, AC-6, AC-9, AC-12) |
| R3-5 | P1 | The folder rule sat where the state folder is not known | adopted: checked in the manager (§5, §9, AC-53) |
| R3-6 | P2 | Model names without a provider could become ambiguous | adopted with another form: custom entries count as usable only in runs with a grant, so names need not be rewritten (§7.6, AC-70) |
| R3-7 | P2 | A new `no_proxy` could hide the user's `NO_PROXY` | adopted (§7.3, AC-13) |
| R3-8 | P2 | Text and list of the default dialog | adopted (§7.1, §7.7, AC-67) |
| R3-9 | P2 | Two texts for one lock event | adopted (§9) |

**Round 4** (P0 in `docs/prd-verify/agent-model-providers-p0-round-4.txt`)

| ID | Severity | Finding | Answer |
|---|---|---|---|
| R4-1 | P0 | The key rule for a new address also blocked saving a draft without a key | adopted: the rule needs an existing vault entry (§6, §7.1, §8, AC-69) |
| R4-2 | P1 | Rows 7 and 9 changed today's text for a missing ChatGPT sign-in | adopted (§7.7, AC-22) |
| R4-3 | P1 | AC-12 could not see `retry-after`, and its limits were unclear | adopted (§11.1, AC-12) |
| R4-4 | P2 | The promise for bare model names was too wide | adopted (§7.6, §13) |

**Confirmation of round 4:** APPROVE, 96/100, 0 P0, 0 P1, 1 P2

| ID | Severity | Finding | Answer |
|---|---|---|---|
| R4-5 | P2 | The rule for a locked vault covered only scheme, host and port, and no criterion tested it | adopted (§7.1, AC-71) |

**Rounds run:** 4 and a confirmation · **Final P0 count:** 0 · **Phase 2d decision:** APPROVE

---

## 1. Goal

Background agents can use only two kinds of models today: Claude through Claude Code, and OpenAI models through Pi with a ChatGPT sign-in. The operator also has other model servers, among them an internal company LLM proxy, and cannot use them. This feature adds a Configuration area to the Agents page where OpenAI-compatible and Anthropic-compatible models are added by hand, imported from Claude Code, Codex or opencode, or proposed by an agent, and where Claude's own sign-in is shown truthfully.

## 1.5 Intent Lock

**Locked on:** 2026-12-24 · **Source:** the operator's messages of that day. Actor and Success are the operator's words. Rows marked *derived* were filled in from them and stand as assumptions (AS1, AS2, AS8, AS11)

| Field | Locked value |
|---|---|
| Actor | The Muya user on the Agents page. Also an agent in a Claude Code, Codex or opencode session, which can only propose |
| Success | A Configuration area exists under the Agents page. A model can be added there. A model can also be defined by means of Claude, Codex or opencode. An OpenAI-compatible model does real work in a Pi agent. An internal company LLM proxy works the same way. Claude is reachable for agents with a subscription or Enterprise account, by the way the research supports |
| Failure *(derived, revised after round 1)* | Muya gives a stored key to an agent. A stored key goes to an address the operator did not approve. An agent changes a provider through Muya's provider tools without the operator, or a command inside the sandbox does. Work meant for a custom provider goes to another vendor. The page says "ready" and the agent then fails to sign in |
| Out of scope *(derived)* | Pi in terminal tabs. A Claude subscription inside Pi |
| Naming | "Configuration" for the area. "Model providers" for the list *(derived)* |
| Business rules *(derived)* | Providers are generic. No company name and no internal address in the repository |

**Fixed constraint, not open to redesign.** Anthropic does not permit third-party apps to offer Claude.ai login or to route requests through plan credentials ([legal page](https://code.claude.com/docs/en/legal-and-compliance), [Agent SDK overview](https://code.claude.com/docs/en/agent-sdk/overview)). So this PRD specifies no Anthropic OAuth in Pi, no subscription bridge and no relay. Subscription and Enterprise users are served by the existing `claude` engine. Pi reaches Claude with a Console API key or through an Anthropic-format gateway.

## 2. Non-goals

- Does not change how Claude Code signs in. Does not store a Claude credential, and never touches a plan credential.
- Does not write to the configuration of Claude Code, Codex, opencode or the user's own Pi.
- Does not protect Muya's own JSON files against an unsandboxed program of the same user (§9).
- Does not add model choice, prices or budgets per project.
- Does not translate between API formats. A provider speaks one of the three formats Pi speaks.

**Do not touch.** The vault's file format and its existing maps · the 45 classic tools, byte for byte · the shapes of existing RPC methods · `gate.js` · the sandbox profile (both as the entry condition of §10 leaves them) · the behaviour of the MCP gateway · classic code under `src-tauri/`.

## 3. Background and context

Pi runs from Muya's own folder, with its own sign-in and settings (`docs/SYSTEM.md` §15.9). Muya writes `settings.json` there with `defaultProvider: "openai"` before each start (`native/crates/muya-core/src/background/pi_setup.rs:85`) and never writes `models.json`, the file in which Pi looks for other model servers. The start gate requires a ChatGPT sign-in when no model is named (`native/crates/muya-core/src/background/pi.rs:45`), and the automatic engine choice does so always (`native/crates/muya-core/src/background/manager.rs:705`).

The only workaround today is to export a key such as `OPENAI_API_KEY` in the login shell. That works only for servers Pi already knows, and it puts a real key outside the Password Store. The Claude row of the page has a separate fault: it asks `claude auth status` with the user's settings loaded (`native/crates/muya-core/src/background/claude.rs:75`), while a run loads none of them, or only those of the project when "Use this project's rules" is on (`native/crates/muya-core/src/background/claude.rs:111`). A probe on 2026-12-24 (Claude Code 2.1.358, throwaway `HOME`, a key set in the user settings) gave "signed in" without the flag and "not signed in" with `--setting-sources ""`. Enterprise users whose organization's gateway is set in user settings can therefore see "Signed in" and still get failing agents.

## 3.5 Industry context and benchmark

### How others solve it

| Approach | Used by | Good | Bad | Source |
|---|---|---|---|---|
| A proxy outside the sandbox adds the key; the agent holds a placeholder | Docker Sandboxes | The key never enters the sandbox. A key is bound to approved hosts. HTTPS only by default | Needs a trusted process on the host | [Docker](https://docs.docker.com/sandboxes/credentials/injection/) |
| Reverse proxy on `127.0.0.1` with a random 256-bit session token, plus method and path rules | nono | Works with every SDK that accepts a base address. Hop-by-hop headers and the token are stripped | "cannot prevent a sandboxed process from misusing" access it was given | [nono](https://nono.sh/docs/cli/features/credential-injection) |
| Gateway with virtual keys that expire | LiteLLM | Same idea on a server, for many users | Needs a server and a database | [LiteLLM](https://docs.litellm.ai/docs/proxy/virtual_keys) |
| Key in the client's config or environment | Codex, opencode, Pi, Claude Code | Simple | Every process of the same user can read it | §18 |

### Option matrix: how Pi gets access to a keyed provider

| # | Approach | ① resilience | ② security | ③ operability | ④ 100x | ⑤ 10 years | Refutation |
|---|---|---|---|---|---|---|---|
| 1 | Real key in `models.json` | good | fails | good | good | poor | An approved command or a bypass agent reads the file. A key on disk in plain text |
| 2 | `$NAME` in `models.json`, real key in Pi's environment | good | fails | good | good | poor | An environment is not a secret store: other processes of the same user must be assumed able to read it |
| 3 | `!command` that prints the key | medium | fails | poor | medium | poor | Whoever can read the command can run it. A locked vault becomes an unclear Pi error |
| 4 | A Pi extension from Muya that asks Muya for the key | medium | fails | medium | good | poor | The key ends up inside a Node process that an agent without a sandbox can attack. Muya could not stop a redirect, clean an error text or end access while the process lives |
| 5 | Muya becomes the model client and Pi gets a custom stream | medium | good | poor | medium | fails | Muya would have to follow three vendor formats and Pi's stream type for ten years |
| 6 | **Proxy in `muyad` that adds the key, reached over a Unix socket** | good | good | good | good | good | Survivor. Its weak point, the way Pi is led to the socket, fails closed (D2) |

### Longevity evidence

| Candidate | Age | Release cadence | EOL / LTS policy | Breaking changes | Use, and what matters here |
|---|---|---|---|---|---|
| `hyper` 1.12, server side | since 2014-11, 1.0 on 2023-11-15 | steady; 1.13.1 was current on 2026-12-24 | none found | none since 1.0 by its version promise | 1.3 billion downloads. Already locked through the HTTP client. Its `server` feature needs `httpdate`, `pin-project-lite` and `smallvec`, which are locked too |
| `reqwest` 0.13.4 as `gateway-http` | since 2016-10 | steady; 0.13.0 on 2025-12-30, 0.13.5 on 2026-09-08 | none found | yes, below 1.0 with each second number | 1.1 billion downloads. Already used by the MCP gateway. Checks certificates with the platform verifier, so an authority trusted in the Mac's keychain is trusted here |
| `reqwest` 0.12 with `rustls-tls` | as above | replaced by 0.13 | none found | as above | **Not usable here**: it has a built-in root list and would never trust a company authority |
| Pi 1.11.0 | on npm under this name since 2026-05-07, 1.0 on 2026-10-01 | very fast: about 70 versions in 8 months; 1.11.0 is from 2026-12-21 | none found | to be expected | Pinned by lock file, the least stable part of this design. §16.5 treats it as replaceable |

Source of the dates and counts: crates.io and the npm registry, 2026-12-24.

### Chosen approach

Option 6. `muyad` already holds the vault, starts the agents and runs the MCP gateway (`docs/SYSTEM.md` §15.1), so it is the one process that can keep the key and end access when a run ends. Pi keeps doing what it is good at, the three API formats.

### Literature and standards

- [OWASP SSRF Prevention](https://cheatsheetseries.owasp.org/cheatsheets/Server_Side_Request_Forgery_Prevention_Cheat_Sheet.html): do not follow redirects; build the request from the matched entry, with scheme, port and path set by the application; connect only to the addresses that were checked. Applied in D4 and D5.
- [RFC 6761 §6.4](https://www.rfc-editor.org/rfc/rfc6761): names ending in `.invalid` never resolve. Applied in D2, so that a missing `fetch` replacement cannot reach a server.
- [Claude Code gateway protocol](https://code.claude.com/docs/en/llm-gateway-protocol): how an Anthropic-format gateway takes its credential. Applied in D9.
- There is no standard for "OpenAI-compatible". This is why §7.4 tests a server instead of trusting the label.

### Adoption evidence

Docker ships credential injection as a product feature, nono and LiteLLM document the same split between a real key and a token for the client. Codex, opencode, Claude Code and Pi each document a setting for another base address, so model servers are already built to be reached this way.

### Compliance

| Regime | Applies | What it requires here |
|---|---|---|
| KVKK / GDPR | yes, for the user's content | Prompts and code go to the server the operator chose. Muya names that server on the form, the card and the approval, and never changes it by itself (D11, D18) |
| Company data rules | yes | An internal proxy keeps the data where the company wants it. With a custom default, an automatic start uses that model, or the custom model the operator saved in the role. A custom model never falls back (D11, D18). Work goes elsewhere only by a choice: a start that names an engine or model, or an engine the operator set in the role |
| Anthropic terms | yes | The fixed constraint of §1.5; enforced in the key field (D9) |
| PCI, HIPAA, SOC 2 | n/a | A local tool; no such data is stored by this feature |

## 4. User flow

**A. Add by hand**
1. The operator opens Agents › Configuration and clicks "Add provider".
2. They pick a type (OpenAI-compatible, OpenAI Responses, Anthropic API, Anthropic-compatible gateway) and enter name, address, key and at least one model. "Load models" fills the list if the server offers one.
3. "Test" sends a few small requests and shows one line per check.
4. **Gate-1:** "Save". The key goes to the Password Store, the rest to Muya's folder.
5. The model appears in the start form, in the role editor and under "Default model for Pi".

**B. Import**
1. "Import" lists what Muya found in Claude Code, Codex and opencode, each with its address, models and "needs a key", and what it left out with the reason.
2. The operator ticks one. The form of flow A opens, filled in, with an empty key field.
3. Gate-1 as above.

**C. Proposed by an agent**
1. In a tab the operator says, for example, "add our proxy to Muya". The agent calls `model_provider_propose`.
2. Muya stores the proposal as waiting, contacts nothing, and shows a notification.
3. The operator clicks "Review". The sheet shows the full address first, and what it "currently resolves to" (this Mac, internal network, internet), looked up only by this click, the models and which session proposed it.
4. **Gate-2:** the operator enters the key and clicks "Approve", or "Reject".

**D. Claude with a subscription or Enterprise account**
1. The Claude row says how Claude Code is signed in, measured the way a run measures it.
2. If the sign-in lives in the user's Claude Code settings, the row says so and offers the switch "Use the sign-in from my Claude Code settings".
3. A short text explains: "Claude plans work through Claude Code. Pi can use Claude only with an API key."

## 4.5 Use cases

### Use case 1: internal company proxy
- **Persona:** platform engineer on a company Mac with a company certificate authority.
- **Trigger:** "Our agents must use the company's LLM proxy."
- **Pre-conditions:** Pi is installed, there is no ChatGPT sign-in, the Password Store exists.
- **Happy path:** Add provider, paste address and key, "Load models", tick two, Test, Save. Muya offers to make the first one Pi's default. Start "Worker" with engine Pi.
- **Success outcome:** the card shows the provider's name and model, and the work is done.
- **Failure path:** without VPN the test says "Can't reach <host>. Check the address and VPN." Nothing is lost; Test can be repeated.

### Use case 2: Enterprise user of Claude Code behind a gateway
- **Persona:** developer whose gateway address and key helper are in `~/.claude/settings.json`.
- **Trigger:** "Background Claude says not logged in, but my terminal works."
- **Happy path:** the Claude row shows "Signed in through your Claude Code settings" with the switch. They turn it on.
- **Success outcome:** the next background Claude agent signs in.
- **Failure path:** still not signed in: the row says so and offers "Sign in to Claude", as today.

### Use case 3: agent proposes a model
- **Persona:** operator who works mostly in a Codex tab.
- **Trigger:** "Define the model you are using for Muya's agents too."
- **Happy path:** Codex proposes address and model id. The operator reviews the address, enters the key, approves.
- **Failure path:** the agent changes the proposal while the sheet is open: Approve answers "This changed after it was shown. Review it again."

### Use case 4: vault locked overnight
- **Persona:** operator who leaves a tab agent working.
- **Trigger:** the tab agent wants a Pi worker after the Password Store locked itself.
- **Outcome:** with "Keep usable while the Password Store is locked" on for this provider, the worker starts. Without it, the start is refused with the existing locked message, and nothing goes to Claude instead. A worker that was already running continues in both cases.

### Use case 5: key leaked, provider must go now
- **Trigger:** "Remove this provider at once."
- **Happy path:** Remove names the two agents using it and offers "Close them and remove". Their access ends before the reply comes back.

## 5. Architecture

```
operator ─ app ──(app-only RPC background.config.*)──┐
tab agent ─ MCP tool ─(broker, verified caller)──────┤
                                                     ▼
                  muyad: Providers (agent-config.json) ── vault map `model_providers`
                                      │ grant per run (kernel process number, key in memory)
     Pi run ──Unix socket model.sock──▶ model proxy ──https──▶ provider
```

**New components**

| Component | Path (proposed) | Purpose |
|---|---|---|
| Providers | `native/crates/muya-core/src/background/providers.rs` | Records, validation, default model, proposals |
| Model proxy | `native/crates/muya-core/src/background/model_proxy.rs` | Socket listener, grants, forwarding |
| Pi's way to the socket | `native/crates/muya-core/src/background/pi/model_fetch.js` | A Pi extension of its own, written and loaded only for runs with a grant (§7.3) |
| Provider test | `native/crates/muya-core/src/background/provider_test.rs` | The checks of §7.4, through the proxy's own code |
| Import | `native/crates/muya-core/src/background/provider_import.rs` | Reads the three clients, returns drafts without secrets |
| Configuration area | `native/app/Sources/App/BackgroundConfiguration.swift`, logic in `native/app/Sources/Logic/` | List, form, import and review sheets |
| Fake provider | `native/crates/muyad/src/bin/model_provider_fixture.rs`, `test-hooks` only | Stands in for a server in tests (§11.1) |
| Stand-in Pi | `native/crates/muyad/tests/fixtures/pi_standin.mjs` | Stands in for Pi in tests that need the bound process (§11.1) |
| Example answers | `native/crates/muyad/tests/fixtures/config-rpc/*.json` | The JSON of §7.1, read by the tests of daemon and page |
| Live check | `native/app/verify-model-providers.sh` | Real app, throwaway stack |

**Modified components**

| Existing part | Change | Stays |
|---|---|---|
| `native/crates/muya-core/src/background/pi_setup.rs` | A new, separate step before every Pi start keeps the `muya-` entries of `models.json` (§7.6). `write_config` and its four callers stay as they are. Pi's environment loses the names and values of §7.6. For a run with a grant the command uses Node's own `process.execPath`, so the started process is Node and not a wrapper; other runs keep today's path. The model list leaves out `muya-` entries, because Muya adds its own | Install, ChatGPT sign-in, `settings.json` |
| `native/crates/muya-core/src/background/pi.rs` | `Spec` carries an optional grant; for a run with a grant: `model_fetch.js` as a second `--extension`, and the `get_state` check before the first task | Gate, sandbox, permission modes |
| `native/crates/muya-core/src/background/worker.rs` | `Launch` gets an optional `on_spawn(pid)`, called after the spawn and before any output is read | Protocols, ending, limits |
| `native/crates/muya-core/src/background/manager.rs` | Resolves the model first; holds the grant in `Running`; `Config` takes the providers, the proxy and `state_dir`; the folder rule of §9 for the engine Pi, at a start and when a closed agent is opened again | Records, limits, ownership, the one-argument `ready` |
| `native/crates/muya-core/src/background/roles.rs` | Gives the manager a role's saved engine and models; `set` refuses a `muya-` name as Claude model | `start`, `pick`, counts, file format |
| `native/crates/muya-core/src/background/claude.rs` | Status and run use the same inputs; the sign-in fields of §7.9; no `muya-` model | Everything else |
| `native/crates/muya-core/src/background/tools.rs` | The two provider tools can never be attached | Groups |
| `native/crates/muya-core/src/credstore.rs` | One new optional map | Format version, all existing calls |
| `native/crates/muya-core/src/gateway/downstream/remote.rs` | `denied`, `vet_addresses`, `credential_param`, `custom_header` and `network_here` become visible to the background module | Their behaviour, and the gateway's own client with `.no_proxy()`. The model proxy builds its own client |
| `native/crates/muya-core/src/gateway/audit.rs` | One more record kind | Files, retention |
| `native/crates/muya-core/src/broker.rs`, `native/crates/muya-mcp/src/main.rs:755` | The two provider tools beside the background tools | Caller checks |
| `native/crates/muyad/src/main.rs:206` | Hands vault, runtime and state folder to the background module | Start order |
| `native/crates/muyad/src/rpc.rs:371` | `background.config.*`; the app-only rule at `native/crates/muyad/src/rpc.rs:714` covers them by prefix | Existing methods |
| `native/crates/muyad/src/vault_idle.rs:104`, `native/crates/muyad/src/rpc_agents.rs:188` | Tell the proxy whether the vault locked by itself or by the operator (§9) | When it locks |
| `native/crates/muya-tool-catalog/src/native_tools.rs`, `native/crates/muya-tool-catalog/src/meta.rs` | Two tools appended; the description of `start_background_agent` no longer says that Pi always uses the ChatGPT plan, and "else claude" becomes "else claude, or pi when the operator set a custom default model" | The 45 classic tools |
| `native/crates/muya-core/Cargo.toml` | `hyper =1.12.0` (`server`, `http1`), `hyper-util =0.1.21` (`tokio`), `http-body-util =0.1.5`: the locked versions, new as direct dependencies. Vulnerability and licence check first | — |
| `native/crates/muyad/Cargo.toml` | `[[bin]]` for the fake provider with `required-features = ["test-hooks"]` | — |
| `native/app/Sources/App/BackgroundAgentsPage.swift`, `BackgroundRoles.swift`, `BackgroundCenter.swift`, `DebugBackgroundAgents.swift` | Page switch, model lists, debug commands for the live check | Agent list, questions |

**Test seams.** All exist only with the feature `test-hooks`, which `muyad` passes on to `muya-core`, and never in a release.

| Seam | Access | Used by |
|---|---|---|
| Name lookups | `MUYA_TEST_MODEL_DNS` names a JSON file `{"host": ["address", …]}`, read again at each lookup. A host that is not in it does not resolve. Each lookup adds the host as a line to the same path with `.log` | AC-14, AC-41, AC-43, AC-55 |
| Limits | `MUYA_TEST_MODEL_LIMITS`, for example `first_byte_ms=1000,idle_ms=1000,state_ms=500` | AC-12, AC-20 |
| Extra root certificate | `MUYA_TEST_MODEL_CA` names a PEM file | AC-15 |
| Counts | RPC `background.config.testStatus` → `{"grants": 1, "heldKeys": 0}` | AC-24, AC-54, AC-64 |

**Dependency direction.** The background module depends on the vault and on the proxy. The proxy knows grants only: not agents, roles or Pi. The import module depends on nothing but a home folder.

**Seams**

```
providers.resolve(model: string) → Target { provider | builtin, model }
  errors: [unknown_provider, unknown_model, disabled, pending, needs_key, changed_outside, vault_locked, no_default]
  idempotency: none (a read)
  auth: the background manager

model_proxy.grant(target, run: string) → Grant        // dropping the Grant revokes it
Grant.bind(pid)                                        // once, from on_spawn; stores pid and kernel process number
  errors: [vault_locked, needs_key, changed_outside, proxy_unavailable]
  idempotency: none
  auth: the background manager and the provider test

HTTP/1.1 POST over model.sock: /m/<provider id>/<fixed path>  → streamed answer of the provider
  errors: §7.3
  idempotency: none; the proxy never retries
  auth: the kernel's identity of the calling process equals the one bound to the grant

broker.model_provider_propose(draft) → { id, status: "pending" }
  errors: [bad_request, looks_like_a_key, limit, forbidden, unverified_caller]
  idempotency: the same draft from the same session returns the same id
  auth: a verified tab agent; never a background agent
```

## 6. Data model

**`agent-config.json`** in `muyad`'s state folder, normally `~/Library/Application Support/Muya/` (new, 0600, written whole and renamed, like `background-roles.json`). `muyad` reads it once at its start and then trusts its memory.

| Field | Content |
|---|---|
| `schema` | `1`. A higher number is read-only: Muya shows "made by a newer Muya", changes nothing, and refuses as for an unreadable file (§13) |
| `providers[]` | See below |
| `piDefaultModel` | `""` = the ChatGPT default; else `<provider id>/<model id>` |
| `defaultLost` | `true` after an unreadable file was set aside, until the operator picks a default (§13) |
| `claudeUserSignIn` | `false` by default (§7.9) |

One provider: `id`, `name`, `approval` (`pending`, `approved`), `enabled`, `api` (`openai-completions`, `openai-responses`, `anthropic-messages`), `baseUrl`, `auth` (`bearer`, `x-api-key`, `none`), `headerNames[]`, `network` (`auto`, `direct`), `plainHttp`, `models[]` (`id`, `name`, `contextWindow`, `maxTokens`, `reasoning`, `images`), `compat` (§7.5), `envNames[]` (§7.6), `source` (`manual`, `codex`, `opencode`, `claude`, `agent`), `proposedBy` (`session`, `at`, `note`), `lastTest` (`at`, outcome per check), `createdAt`, `changedAt`.

**No secret is in this file.** Header values count as secrets, because Muya cannot tell which ones are.

**Vault map `model_providers`** (new optional field beside `gateway_oauth`, `native/crates/muya-core/src/credstore.rs:120`): provider id → `{ key, headers: {name: value}, destination, keepWhileLocked }`. An entry exists when `auth` is not `none` or `headerNames` is not empty. The credential lists of SSH, secrets and operations never contain these entries.

**Destination.** `destination` holds the approved fields themselves, not a hash: `api`, `baseUrl`, `auth`, `headerNames`, `network`, `plainHttp`. The proxy connects to the destination **from the vault**. If one of the six fields in `agent-config.json` differs, the provider is `changed_outside`. Fields are compared after this normal form, which is also the stored form:

- `baseUrl`: scheme and host in lower case, host in ASCII (IDNA), default port removed, no trailing `/`, no user, password or fragment, query kept in its order. Test vector: `HTTPS://Models.Example.test:443/v1/?a=1` becomes `https://models.example.test/v1?a=1`.
- `headerNames`: lower case, sorted by byte, no duplicates. The other fields: exact.

Field-by-field comparison has no byte format to version. A field added later has a default that means "as before".

**States of a provider**

| State | Meaning | Leaves it by |
|---|---|---|
| `pending` | Proposed by an agent | Approve → `ready` or `needs_key`; Reject or 7 days → deleted |
| `needs_key` | A key or header value is required, and the unlocked vault holds no entry | The review sheet with the full address, and the key. Entering the key is a new approval, never a bare key field. Without a key it can be saved, renamed and edited, and stays `needs_key` |
| `ready` | Usable | — |
| `disabled` | Switched off by the operator | Switched on |
| `changed_outside` | The file's destination differs from the vault's | Operator reviews and approves it, or removes it. If scheme, host or port differ from the vault's, only with the key entered again (§7.1) |

While the vault is locked, `needs_key`, `changed_outside` and `ready` cannot be told apart. `get` then answers `locked`, and the page shows "Password Store locked" beside the provider. `locked` is only an answer, never stored.

**Retention.** Providers: until removed. Proposals: 7 days. Grants: memory only, for one run.

**Ids.** `muya-<slug of the name, at most 20 characters>-<12 random hex>`. Fixed at creation and unchanged by a rename. 48 random bits make a repeat practically impossible, so no list of old ids is kept. Model ids: 1 to 80 characters from the set `is_model` accepts (`native/crates/muya-core/src/background/manager.rs:701`). `<provider id>/<model id>` must stay within its limit of 100 (38 + 1 + 61 for the longest slug); the form checks the sum.

## 7. API contracts

### 7.1 App RPC (operator only)

| Method | Request | Answer |
|---|---|---|
| `background.config.get` | — | providers with state, `rev`, `usedBy[]` (agent names), default model, Claude sign-in state, vault state. No secret, not even its length |
| `background.config.save` | `id?`, record fields, `key?` or `keyFrom?`, `headers?`, `keepWhileLocked?`, `closeAgents?`, `shown` (the `rev` the form was opened with) | the provider |
| `background.config.remove` | `id`, `closeAgents?` | — |
| `background.config.enable` | `id`, `on` | — |
| `background.config.setDefault` | `model` | — |
| `background.config.endAccess` | — | —. "End all model access now": ends every grant, forgets every held key, and locks the vault if it is unlocked. Works while the vault is locked |
| `background.config.claudeSignIn` | `on` | — |
| `background.config.place` | `id` | `this Mac`, `internal network`, `internet` or `unknown`: what the host resolves to now. Called only by the operator's click on "Review" |
| `background.config.test` | `id`, or a draft with `key?` or `keyFrom?` | `testId`; results arrive as events |
| `background.config.testCancel` | `testId` | — |
| `background.config.models` | as `test` | model ids the server lists |
| `background.config.import` | — | drafts and skipped entries |
| `background.config.approve` | `id`, `shown`, `place`, `key?` or `keyFrom?`, `headers?`, edited fields | the provider |
| `background.config.reject` | `id` | — |

- **Answers.** Methods with "—" answer `{}`. `save` and `approve` answer `{"provider": …}` with a provider as in `get`. Optional fields that have no value are left out, never `null`. Times are milliseconds since 1970.

`background.config.get`:

```json
{
  "schema": 1,
  "readOnly": null,
  "vault": "unlocked",
  "piDefaultModel": "muya-example-7f3a91c04b2d/example-model",
  "defaultState": "ok",
  "rolesWithBuiltinModel": [{"id": "recheck", "name": "Recheck", "piModel": "openai/example-large"}],
  "claude": {"signedIn": true, "source": "userSettings", "host": "models.example.test", "useUserSignIn": false},
  "providers": [{
    "id": "muya-example-7f3a91c04b2d", "rev": "b1946ac92492d234", "name": "Example proxy",
    "state": "ready", "approval": "approved", "enabled": true,
    "api": "openai-completions", "baseUrl": "https://models.example.test/v1",
    "auth": "bearer", "headerNames": ["x-team"], "network": "auto", "plainHttp": false,
    "keepWhileLocked": false, "envNames": ["EXAMPLE_KEY"],
    "models": [{"id": "example-model", "name": "Example model", "contextWindow": 128000, "maxTokens": 16384, "reasoning": false, "images": false}],
    "compat": {"maxTokensField": "max_tokens"},
    "source": "agent", "proposedBy": {"session": "docs tab", "at": 1798070400000, "note": "The proxy this tab uses"},
    "lastTest": {"at": 1798070460000, "checks": [{"check": 1, "outcome": "passed"}, {"check": 2, "outcome": "failed", "text": "The key was rejected."}]},
    "usedBy": ["Sums"], "createdAt": 1798070400000, "changedAt": 1798070400000
  }]
}
```

| Field | Values |
|---|---|
| `readOnly` | `null`, or the sentence that says why nothing can be changed. The one field that may be `null` |
| `vault` | `missing`, `locked`, `unlocked` |
| `defaultState` | `ok`, `missing` (its provider or model is gone), `lost`: `defaultLost` of §6 is `true`, or the file is from a newer Muya (§13) |
| `rolesWithBuiltinModel` | Roles with a saved built-in Pi model and no saved engine. A custom default overrides that model (§7.7, row 6) |
| `claude.source` | `account`, `userSettings`, `none`. `host` only with `userSettings` and an address |
| `state` | A state of §6, or `locked` when the vault is locked and the provider needs it |
| `keepWhileLocked` | Left out while the vault is locked, because it lives there |

`background.config.save`, request for a new provider, and the start of a request that edits one:

```json
{"provider": {"name": "Example proxy", "api": "openai-completions", "baseUrl": "https://models.example.test/v1",
  "auth": "bearer", "headerNames": ["x-team"], "network": "auto", "plainHttp": false, "enabled": true,
  "models": [{"id": "example-model"}], "compat": {}, "envNames": [], "source": "manual"},
 "key": "…", "headers": {"x-team": "…"}, "keepWhileLocked": false}
```

```json
{"id": "muya-example-7f3a91c04b2d", "shown": "b1946ac92492d234", "provider": {"name": "New name"}, "closeAgents": false}
```

An edit names only the fields that change. `approve` has the same form plus `place`; `test` and `models` take `{"id": …}` or `{"provider": …, "key": …}`.

`background.config.models`: `{"models": [{"id": "example-model", "contextWindow": 128000}]}`. `background.config.place`: `{"place": "internal network"}`. `background.config.test`: `{"testId": "t-1"}`.

`background.config.import`:

```json
{
  "clients": [{"client": "codex", "result": "found"}, {"client": "opencode", "result": "format not recognised"}, {"client": "claude", "result": "nothing found"}],
  "drafts": [{"client": "codex", "provider": {"name": "Example", "api": "openai-responses", "baseUrl": "https://models.example.test/v1",
    "auth": "bearer", "headerNames": [], "models": [{"id": "example-model", "contextWindow": 128000}], "envNames": ["EXAMPLE_KEY"], "source": "codex"},
    "needsKey": true, "keyHint": "your Codex setup reads it from EXAMPLE_KEY"}],
  "skipped": [{"client": "codex", "name": "corp", "reason": "It signs in with a helper program."}]
}
```

- A draft's `provider` can be sent to `save` as it is, with the key added.
- `rev` is an opaque text: the start of the SHA-256 of the record as this `muyad` holds it. It is made and compared by the same process, so its byte form is not a contract.
- **A stored key never follows to a new address.** If the vault has an entry for the provider, and scheme, host or port of the request differ from the destination in that entry, `muyad` refuses `save` and `approve` with `KEY_REQUIRED`, unless the request brings a new `key` or `keyFrom` (when `auth` is not `none`) and a value for every name in `headerNames`. The page cannot skip this. If the vault has no entry, there is no stored key to protect: `save` and `approve` without a key succeed, the provider is `needs_key`, and nothing is sent to it. Its key is then entered through the review sheet. A `needs_key` provider can be renamed and edited like any other. While the vault is locked, `save` or `approve` that changes any destination field, the key, a header value or `keepWhileLocked` of a provider whose stored record needs a key gets `VAULT_LOCKED`.
- `keyFrom` is the id of a Password Store entry the operator chose. `muyad` copies the value; the app never sees it. Only the app can send it, and the audit line says that it was used, not which entry.
- **Errors.** `background_call` returns `Result<Value, String>`. The text is `CODE: sentence for the operator`, the form the broker uses already. Codes: `VAULT_LOCKED`, `VAULT_MISSING`, `IN_USE` (the sentence names the agents), `CHANGED`, `BAD_FIELD` (the sentence starts with the field name in quotes), `SUBSCRIPTION_TOKEN`, `KEY_REQUIRED`, `NEWER_FILE`, `NOT_FOUND`, `LIMIT`.
- **Events.** `background-config-changed`, without content. `background-config-test` with `{testId, check: 1..4, outcome: "running" | "passed" | "failed" | "skipped", text, cachedTokens?, suggestedCompat?: {field, value}}`, and at the end `{testId, done: true}`. Neither contains a key, a header value or an answer of the model.

### 7.2 Tools for tab agents

| Tool | Input | Answer |
|---|---|---|
| `model_provider_propose` | `name`, `api`, `url`, `models[]` (`id`, optional limits), optional `auth`, `headerNames[]`, `note` (200 characters) | `id`, `status: "pending"`, and the sentence that the operator must approve it in Muya › Agents › Configuration and enter the key there |
| `model_provider_list` | — | per provider: `model` names as `start_background_agent` takes them, `state`. No address, no key status beyond the state |

Rules: an unknown argument is refused. A value in any argument that starts with `sk-`, `sk_`, `rk_`, `ghp_`, `gho_`, `ghs_`, `github_pat_`, `glpat-`, `xoxb-`, `xoxp-`, `AKIA`, `ASIA`, `AIza`, `hf_`, `Bearer `, `Basic ` or `-----BEGIN`, or that has the form `eyJ….….…` of a signed token, is refused with "Never send a key" and is neither stored nor logged. At most 8 proposals wait at the same time, and 3 per session. A second proposal with the same name from the same session replaces the first and has a new `rev`. Header names follow §7.3. An agent cannot edit, approve, enable or remove. Muya makes no DNS or network request for a proposal until the operator clicks "Review".

### 7.3 The model proxy

| Topic | Rule |
|---|---|
| Listener | Unix socket `model.sock` in the state folder, mode 0600, HTTP/1.1. Opened with the first grant; a left-over file is replaced. The name is as long as `muyad.sock`, so it fits the 104 bytes of a socket address wherever that one does; if not, `proxy_unavailable`. There is no TCP port |
| Who may call | At every accept `muyad` asks the kernel for the caller's process id, as the broker does (`native/crates/muya-core/src/broker.rs:4909`), and for its kernel process number, which is never reused (`native/crates/muya-core/src/background/lineage.rs:33`). Both must equal those bound to a live grant. A child of Pi, such as its shell, is another process and is refused. The grant is looked up again at every request |
| Pi's side | Pi's address is `https://muya.invalid/m/<provider id>`. `model_fetch.js` replaces `globalThis.fetch` when it is loaded, and only if `MUYA_MODEL_SOCKET` is set. It takes a text, a `URL` or a `Request`. If the host is exactly `muya.invalid`, it sends the request with `node:http`: `http.request({socketPath, method, path, headers, signal})`, plain HTTP/1.1 without TLS because the socket never leaves the Mac, and answers with `new Response(Readable.toWeb(res), {status, headers})`. Every other request goes to the previous `fetch`. The file uses only modules of Node and exports a function that does nothing else, as Pi expects of an extension |
| If that is missing | `.invalid` never resolves (RFC 6761), so the request fails, and no prompt and no key leaves the Mac. So that not even the name goes to an HTTP proxy, such a run also gets an extended exception list: Pi reads `no_proxy` and, only if that is missing, `NO_PROXY`. Muya takes the list that counts, adds `muya.invalid`, and writes the same value to both |
| Order of checks | connections (at most 32), process identity, path, headers, body. A caller that is not allowed never uses body memory |
| Accepted requests | `POST` with the fixed path of the provider's format: `/chat/completions`, `/responses`, `/v1/messages`. The one query accepted is `beta=true` on `/v1/messages`. The provider in the path must be the grant's |
| Model | The body's `model` must be in the provider's list. Otherwise 403 |
| Upstream address | The base address from the vault (or from the record, if the provider has no secret), plus the fixed path, plus the stored query. Nothing from the request's address is used |
| Request headers | Passed on: `content-type`, `accept`, `user-agent`, `anthropic-version`, `anthropic-beta`, `idempotency-key`, `x-client-request-id`. Then the provider's own headers and the key are set, marked as sensitive. All others are dropped, Pi's placeholder key among them |
| Header names a provider may have | What `custom_header` of the MCP gateway allows (`native/crates/muya-core/src/gateway/downstream/remote.rs:295`), without `cookie`, `x-api-key`, `forwarded` and names starting with `x-forwarded-`. Values: at most 8 KiB, no CR, LF or NUL |
| Answer headers | Passed on: `content-type`, `retry-after`, `retry-after-ms`, request ids and rate-limit headers. All others are dropped, `set-cookie` and `location` among them |
| Redirect | Never followed. 502 with `redirect` |
| Retries | None. Pi has its own |
| Sizes | Request body at most 32 MiB, headers 64 KiB, one answer 64 MiB |
| Times | Request headers 10 s, body 60 s, connecting 10 s, first answer byte 285 s, silence within a stream 285 s, one request 60 min |
| Parallel | 4 requests per run, 24 in total, and 256 MiB of request bodies in total. More: 429 with `retry-after: 1` |
| Back-pressure | The next piece is read from the provider only after the last one was written to Pi. At most 256 KiB waits per request |
| Pi goes away | The upstream request is ended within 1 s |
| TLS | The Mac's own trust store, so a company authority installed in the keychain works. There is no switch to skip the check |
| Address check | At every connect the name is resolved, `denied` ranges of the MCP gateway (metadata, link-local, multicast, reserved) are refused, and the connection goes to a checked address (`native/crates/muya-core/src/gateway/downstream/remote.rs:93`, `:330`) |
| HTTP proxy | `network: auto` follows `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` of the login shell, as the CLIs do. The proxy then resolves the name, so only an address literal can be checked. A SOCKS address is not supported: 502 `proxy_unsupported`. `direct` never uses one |
| Plain HTTP | Free for loopback. For an internal address only with the operator's tick "Send the key without encryption", and never through an HTTP proxy. At every connect all resolved addresses must still be internal, else 502 `plain_http`. Refused for internet addresses. `save` looks up the name only for `http://`: an internet address is refused, a name that does not resolve now (VPN off) is accepted with the tick, because each connect checks again |
| Errors | JSON in the shape of the provider's format with the sentence of the table below, so that Pi shows it on the card. A process that never had a grant gets its connection closed without an answer |
| Error bodies of the provider | At most 64 KiB, and every occurrence of the key and header values is replaced before Pi sees them |

| Status and code | Sentence. "Example proxy" stands for the provider's name |
|---|---|
| 401 `run_ended`, vault locked by the operator or `endAccess` | "The Password Store was locked, so this agent has no access to Example proxy." |
| 401 `run_ended`, provider switched off | "Example proxy was switched off." |
| 401 `run_ended`, any other end | "This run has ended." |
| 403 `model_not_allowed` | "This model is not in the list of Example proxy." |
| 404 `not_found` | "Muya does not pass on this kind of request." |
| 413 `too_large` | "The request is larger than 32 MB." |
| 429 `busy` | "Too many requests at once. Pi tries again." |
| 502 `unreachable` | "Can't reach Example proxy. Check the address and VPN." |
| 502 `tls` | "The certificate of Example proxy is not trusted on this Mac." |
| 502 `redirect` | "Example proxy redirects to another address. Enter the final address." |
| 502 `plain_http` | "Example proxy is no longer inside your network. The key was not sent." |
| 502 `proxy_unsupported` | "Your shell sets a SOCKS proxy, which Muya cannot use. Set the network to direct." |
| 504 `timeout` | "Example proxy did not answer in time." |

After a grant has ended, `muyad` keeps its process number and the reason until that process is gone, so that the process gets the sentence and nothing else.

### 7.4 The test

It runs only on the operator's click, one at a time, through a one-time grant of the same proxy. It stops at the first failed required check. Each check has a limit of 60 s.

| # | Check | Required |
|---|---|---|
| 1 | Model list (`GET <base>/models`, for Anthropic `/v1/models`), asked by `muyad` itself, not through the proxy's Pi paths | no |
| 2 | A short streamed answer | yes |
| 3 | A forced call of a harmless tool, with streamed arguments | yes |
| 4 | One real turn of Pi with one shell command, if Pi is installed | yes, if installed |

**A draft that is not saved** is tested under a temporary id. Check 4 always uses a fresh 0700 folder under the user's temporary folder, with its own Pi configuration, sessions and empty work folder, a link to the installed Pi, and a `models.json` that holds only this provider. The agent runs in the sandboxed mode, without attached tools. The check passes if the model then has written `ok` into `muya-test.txt` in that folder with a shell command, as the task asks. Folder and grant are gone when the test ends. A draft uses the stored key only if its destination equals the one in the vault; otherwise the key must be entered.

**All texts**

| Case | Text |
|---|---|
| Check 1: no list | "This server gives no model list. Type the model names." |
| `unreachable` | "Can't reach <host>. Check the address and VPN." With an HTTP proxy in use: "Can't reach <host> through your HTTP proxy." |
| `tls` | "The certificate is not trusted on this Mac." |
| 401, 403 | "The server refused the sign-in. The key is wrong, or the address is not the path for models." (`docs/prd-autonomous-model-providers.md` §7.5) |
| 404 | "No such path or model. Check `/v1` and the type." |
| 3xx | "The server redirects to another address. Enter the final address." |
| `text/html` | "This address answers with a web page, not with a model. Check the address." |
| 429 | "The server says there were too many requests. Try again later." |
| 429 that names credit, billing or `insufficient_quota` | "The account of this key has no credit left, or its limit is used up. Waiting may not help: check the plan and billing at the provider." |
| Any 429 with a message, when the operator runs the test | the sentence above, then "It said: " and the message |
| Another 4xx, or 5xx | "The server answered with error <status>." and the cleaned text, at most 300 characters |
| An answer in one piece | "The server does not stream." |
| Another format | "The answer is not in the chosen format. Check the type." |
| Check 3: no call | "This model did not call a tool, so it cannot run agents." |
| Check 4 | Pi's own error, or "Install Pi to finish the test." |
| `timeout` | "No answer within 60 seconds." |
| `plain_http` | "This address is no longer inside your network. The key was not sent." |
| `proxy_unsupported` | "Your shell sets a SOCKS proxy, which Muya cannot use. Set the network to direct." |

When a 400 names a field that §7.5 can change, the result offers the change as a button and the test starts again. Check 3 sends the same long prefix twice and shows the number of cached tokens the server reports, or "no caching reported". A failed test does not forbid saving; the row then shows "Test failed".

### 7.5 Compatibility settings

Pi guesses a server's peculiarities from its address and provider name. Here it sees only `muya.invalid` and a `muya-` id, so nothing is recognised. Muya therefore writes every setting of this table explicitly; "not set" means that the field is left out.

| Format | Starting values | Can be changed |
|---|---|---|
| `openai-completions` | `supportsStore` off, `supportsDeveloperRole` off, `supportsReasoningEffort` off, `maxTokensField` `max_tokens`, `supportsUsageInStreaming` on, `supportsFinishReason` on, `supportsStrictMode` off, `cacheControlFormat` not set, `requiresToolResultName`, `requiresAssistantAfterToolResult`, `requiresNonNullAssistantContent`, `requiresToolsWithToolHistory`, `requiresThinkingAsText` and `requiresReasoningContentOnAssistantMessages` off, `thinkingFormat` `openai` | all of these |
| `openai-responses` | `supportsDeveloperRole` on, `supportsLongCacheRetention` off, `supportsMaxOutputTokens` on, `promptCacheKeyMode` `auto` | all of these |
| `anthropic-messages` | `supportsLongCacheRetention` off, `supportsEagerToolInputStreaming` off for a gateway and on for Anthropic itself, `supportsTemperature` on, `supportsCacheControlOnTools` on, `forceAdaptiveThinking` off | all of these |

`cacheControlFormat` can only be `anthropic` or not set. Pi sets it by itself only for one known service, so Claude behind an OpenAI-format proxy would pay the full input price in every turn. When a model id contains `claude` and check 3 reports no cached tokens, the test offers `anthropic`.

Only booleans and the listed enumerations are accepted, never free text. A known host gets a better starting set from a small table in Muya. Model limits start with Pi's own defaults (128000 context, 16384 output, no reasoning, text only) and are shown as editable.

### 7.6 What Muya writes for Pi

**`models.json`** in Muya's Pi folder. One step keeps it, before **every** Pi start, with or without a grant, under one lock, whole and renamed. Muya owns only the entries whose name starts with `muya-`: it replaces all of them with the providers that are approved and enabled, and leaves other entries alone. Without any provider it only removes its entries; it does not create the file, and it writes nothing if nothing changes. Sign-in, install and the model list never write it. One entry per format, with `compat` shortened to a few of the fields of §7.5:

```json
{"providers": {
  "muya-example-7f3a91c04b2d": {
    "name": "muya-example-7f3a91c04b2d", "baseUrl": "https://muya.invalid/m/muya-example-7f3a91c04b2d",
    "api": "openai-completions", "apiKey": "$MUYA_MODEL_RUN",
    "compat": {"supportsStore": false, "supportsDeveloperRole": false, "supportsReasoningEffort": false,
      "maxTokensField": "max_tokens", "supportsUsageInStreaming": true, "supportsFinishReason": true, "supportsStrictMode": false},
    "models": [{"id": "example-model", "contextWindow": 128000, "maxTokens": 16384, "reasoning": false, "input": ["text"]}]},
  "muya-second-0b52d6e8f713": {
    "name": "muya-second-0b52d6e8f713", "baseUrl": "https://muya.invalid/m/muya-second-0b52d6e8f713",
    "api": "openai-responses", "apiKey": "$MUYA_MODEL_RUN",
    "compat": {"supportsDeveloperRole": true, "supportsLongCacheRetention": false, "supportsMaxOutputTokens": true},
    "models": [{"id": "example-model", "contextWindow": 128000, "maxTokens": 16384, "reasoning": false, "input": ["text"]}]},
  "muya-third-c94e07a1d865": {
    "name": "muya-third-c94e07a1d865", "baseUrl": "https://muya.invalid/m/muya-third-c94e07a1d865",
    "api": "anthropic-messages", "apiKey": "$MUYA_MODEL_RUN",
    "compat": {"supportsLongCacheRetention": false, "supportsEagerToolInputStreaming": false},
    "models": [{"id": "example-model", "contextWindow": 128000, "maxTokens": 16384, "reasoning": false, "input": ["text"]}]}}}
```

- The text has no port, no secret and nothing that belongs to one run, so runs that start together do not disturb each other.
- `apiKey` is the constant text `$MUYA_MODEL_RUN`. The variable has the value `1`, is no secret, and exists only in runs with a grant. In every other run Pi treats these providers as not signed in. So a saved role with a bare model name, such as `example-large`, still gets the signed-in provider it gets today, even if a custom provider lists the same id. This holds for ids in Pi's own catalog; for others see §13. The names in `--model` are not rewritten. Pi runs a value that starts with `!` as a command and replaces `$NAME`, so no text from the operator, an import or an agent ever goes into `apiKey` or `headers`. Extra headers are added by the proxy and never written here. Display names are left out.

**Pi's environment.** A run with a grant gets `MUYA_MODEL_SOCKET`, `MUYA_MODEL_RUN=1` and `--extension` with `model_fetch.js` before the gate's, and Node gets `--disable-sigusr1`, because the process now has access to a provider and needs no debugger. The option is left out if `node --disable-sigusr1 --version` fails. From **every** Pi run, ChatGPT runs included, Muya removes the following. Claude runs keep their environment, because a key there may be Claude's own sign-in.

1. each variable named in a provider's `envNames`: the names found at import, and names found by rule 2 earlier;
2. each variable whose value equals a stored key or header value of at least 8 characters. Names found this way are added to `envNames`. The comparison is made at each unlock, at each save, and at each start while the vault is unlocked.

`PATH`, `HOME`, `TMPDIR`, `USER`, `SHELL`, `LANG` and `NODE_EXTRA_CA_CERTS` are never removed by name. While the vault is locked only rule 1 applies, and rule 2 for keys still held in memory. The provider's form lists the removed names.

### 7.7 Which model a Pi agent gets

1. The table decides engine and model. The first row that fits counts. "Built-in" is a model that is not a `muya-` one. The default is *custom*, *ChatGPT* (`piDefaultModel` is empty) or *lost* (`defaultState` is `lost`). A custom default whose provider or model is missing is still custom. Without a role, the role's columns are "none".

   | Row | The start names | Role's saved engine | Role's saved Pi model | Default | Result |
   |---|---|---|---|---|---|
   | 1 | a model | any | any | any | that model, with the engine the start names. Without one: Pi for a `muya-` model; else, with a role, Pi if the name has a `/` and Claude if not; without a role, Claude. The last two are as today |
   | 2 | Claude | any | any | any | Claude with the role's Claude model |
   | 3 | nothing | Claude | any | any | Claude with the role's Claude model |
   | 4 | Pi or nothing | any | custom | any | Pi with the role's model |
   | 5 | Pi or nothing | Pi | built-in | any | Pi with the role's model |
   | 6 | Pi or nothing | none or Claude | none or built-in | custom | Pi with the default |
   | 7 | Pi or nothing | Pi | none | custom or ChatGPT | Pi with the default |
   | 8 | Pi | none or Claude | built-in | ChatGPT | Pi with the role's model |
   | 9 | Pi | none or Claude | none | ChatGPT | Pi with the default |
   | 10 | nothing | none | none or built-in | ChatGPT | as today: with a role the choice between Claude and Pi, without a role Claude |
   | 11 | Pi or nothing | any | none or built-in | lost | refused: "Choose a default model under Agents › Configuration." |

   A ChatGPT default without a ChatGPT sign-in is refused in rows 7 and 9 with the text of today: "Pi is not signed in. Sign in with ChatGPT on the Agents page first." (`native/crates/muya-core/src/background/pi.rs:45`). The new text belongs to row 11 only. With a lost default, rows 1 to 5 still work, because the start or the operator's role settings name what to use.
2. A `muya-` name must match a stored provider and model exactly. Pi's own matching accepts parts of names, so it is never relied on.
3. The model is fixed at the first start. A custom model that came from the role or the default is written to the agent's record in full, so a later message goes to the same provider even if the default has changed since. An empty model in a record always means the ChatGPT default, as in the records of today.
4. Only for a run with a grant: after the gate reports in, and before the first task, Muya sends `get_state` and compares `model.provider`, `model.id`, `model.api` and `model.baseUrl` of the answer with what it wrote. A difference ends the agent with "Pi chose another model than the one asked for." No answer within 10 s ends it with "Pi did not say which model it uses." Runs without a grant are not asked, as today.
5. **A `muya-` model works only with Pi.** With the engine Claude it is refused before a process starts: at a start, when a role is saved, and when a closed agent is opened again. Text: "This model works only with Pi." A start that names only a `muya-` model, with or without a role, means Pi.

**In words.** A start is *automatic* when it names no engine and no model, and the role has no saved engine. A custom default takes over every automatic start and also beats a built-in model saved in a role on automatic (row 6). Only row 10 with a role asks which engine is ready; the manager settles all other rows before that.

**A run whose model is a custom one never moves** to another engine, provider or model. If it cannot run, the start is refused with the reason.

| State of the resolved custom model | Result, automatic or named | Text, for a provider called "Example proxy" |
|---|---|---|
| `ready`, also when the last test failed | starts | — |
| vault locked, key not held | refused | the existing locked message |
| `disabled` | refused | "Example proxy is switched off under Agents › Configuration." |
| `pending` | refused | "Example proxy waits for your approval under Agents › Configuration." |
| `needs_key` | refused | "Example proxy has no key. Enter it under Agents › Configuration." |
| `changed_outside` | refused | "Example proxy was changed outside Muya. Review it under Agents › Configuration." |
| provider or model missing | refused | "The model example-model no longer exists. Choose another one." |
| Pi missing | refused | the existing "Pi is not installed" message |
| the socket cannot be opened | refused | "Muya could not open its model connection." |

ChatGPT usage plays no part for a custom model. Choosing a custom default shows: "Agents on automatic then use Pi with this model, never Claude, except roles with their own custom model." If `rolesWithBuiltinModel` is not empty, it adds: "This also replaces the model saved in: Recheck." with the names of the roles.

### 7.8 Import rules

| Client | Read | Becomes | Left out, with the reason shown |
|---|---|---|---|
| Codex | `config.toml` in `$CODEX_HOME` or `~/.codex`, and profile files beside it: `model_providers.<id>` with `name`, `base_url`, `wire_api`, `query_params`, header names; `model`, `model_context_window` | `openai-responses`; one model per file that names one | Built-in ids, `requires_openai_auth`, sign-in helpers (`auth.command`), Bedrock, a missing address |
| opencode | the global `opencode.json` or `opencode.jsonc`, both layouts (`provider` and `providers`) | `@ai-sdk/openai-compatible` → completions, `@ai-sdk/openai` with a base address → responses, `@ai-sdk/anthropic` with a base address → Anthropic format; models with limits | Other packages, entries without an address, `auth.json` |
| Claude Code | `env` in the user's `settings.json`, and the same names in the login environment: `ANTHROPIC_BASE_URL`, model names, header names | `anthropic-messages`; `ANTHROPIC_AUTH_TOKEN` → `bearer`, `ANTHROPIC_API_KEY` → `x-api-key` | Claude.ai sign-in, `apiKeyHelper`, Bedrock, Vertex, Foundry |

For all three: project files are not read, because a cloned repository could plant an address. Files above 1 MiB and links that lead out of the home folder are refused. A file that has none of the known layouts is reported as "format not recognised", apart from "nothing found". A key is never copied; the draft says where it lives by variable name ("your Codex setup reads it from `EXAMPLE_KEY`"), or "in the file". These names become the provider's `envNames` (§7.6). `{env:X}` gives the name `X`, and `{file:…}` is never opened. A `query_params` entry becomes part of the address unless its name is on the gateway's list of credential names. An import is a copy; later changes in the client do not reach Muya.

### 7.9 Claude Code: sign-in from the user's settings

A background Claude run loads no user settings, so a sign-in that lives there is not found. With the switch `claudeUserSignIn` on, `muyad` reads the user's `settings.json` at each start and passes on these fields only:

| Field | How it is passed |
|---|---|
| `apiKeyHelper` | in the settings file of this run |
| From `env`: `ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_API_KEY`, `ANTHROPIC_CUSTOM_HEADERS`, `ANTHROPIC_MODEL`, `ANTHROPIC_DEFAULT_OPUS_MODEL`, `ANTHROPIC_DEFAULT_SONNET_MODEL`, `ANTHROPIC_DEFAULT_HAIKU_MODEL`, `CLAUDE_CODE_API_KEY_HELPER_TTL_MS`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX`, `CLAUDE_CODE_SKIP_BEDROCK_AUTH`, `CLAUDE_CODE_SKIP_VERTEX_AUTH`, `AWS_BEARER_TOKEN_BEDROCK`, `ANTHROPIC_BEDROCK_BASE_URL`, `ANTHROPIC_VERTEX_BASE_URL`, `ANTHROPIC_VERTEX_PROJECT_ID`, `CLOUD_ML_REGION`, `AWS_PROFILE`, `AWS_REGION`, `NODE_EXTRA_CA_CERTS` | in the environment of that Claude process, never in its arguments |

- **Not together with project rules.** A project's settings can override these fields, so the two are not combined. With the switch on, a Claude start or a reopened agent with "Use this project's rules" is refused before a process starts: "The project's rules cannot be combined with the sign-in from your Claude Code settings. Start without them, or sign in to Claude." The start form shows this beside the option.
- `--setting-sources` is therefore always empty when these fields are passed on. Hooks, permission rules, plugins and sandbox exceptions of the user and of the project are not loaded.
- There is exactly one `--settings` argument. With the switch on it names a 0600 file, `claude-settings/<agent id>.json` in the state folder, so that a helper command does not stand in the process list. For a role that only reads, the file also holds the sandbox object of today. The file is removed when the run ends, and left-over ones when `muyad` starts. With the switch off nothing changes.
- A value that contains `sk-ant-oat` is not passed on. The row then says "Sign in to Claude" instead.
- The values go from the user's own Claude settings to the user's own Claude Code, as Claude Code itself would do. Muya stores, logs and shows none of them. They are never offered to Pi.
- Project settings are not read for this. Not covered: Microsoft Foundry, and the settings that renew AWS credentials with a command (`awsAuthRefresh`, `awsCredentialExport`). The row then stays "not signed in".
- The names are those of the [list of environment variables](https://code.claude.com/docs/en/env-vars); `AWS_PROFILE` is a standard AWS name that is not on it.

**The status row** runs `claude --setting-sources "" auth status` with the environment of a run. If that says "not signed in", it runs once more with the fields above. If only the second says "signed in", the row shows "Signed in through your Claude Code settings" and offers the switch.

## 8. Frontend

**Page.** The Agents page gets a switch at the top: **Agents | Configuration**. "Connections" moves into Configuration. When an engine an agent needs is not ready, the Agents view shows one line with a link. All parts come from the form and modal kit the page uses already (`native/app/Sources/App/ModalParts.swift`, `native/app/Sources/SSH/SSHForm.swift`). UI text is English, colours only from the theme.

**Configuration, top to bottom**

| Block | Content |
|---|---|
| Claude | Status, plan usage, "Check again", "Sign in to Claude", the switch "Use the sign-in from my Claude Code settings" with the helper "Needed when your organization's gateway or key is set there. Hooks and permissions from there stay off." |
| Pi | Install, ChatGPT sign-in, plan usage, as today |
| Default model for Pi | "ChatGPT default" or one of the custom models |
| Model providers | One row per provider: name, host, format, number of models, state; Test, Edit, switch, Remove. "Add provider" and "Import" |
| Waiting for you | Proposals with "Review" |
| "End all model access now" | A button that also works while the Password Store is locked (`endAccess`). It asks once: "Agents that use a model provider lose access at once. Providers with a key need an unlock before they work again." |

**States.** Loading: rows keep their last content. Empty: "No model providers yet. Add one, or import what Codex, opencode or Claude Code already use." Locked: a line with "Unlock". Newer file: read-only with the reason. Error: the row keeps its data and shows the text.

**Form.** Fields with an error show it below the field. The key field is a secure field, empty when editing ("Leave empty to keep the stored key"), cleared after use. If a key is stored, a new scheme, host or port needs the key and all header values again; `muyad` enforces it (§7.1). Without a stored key the form can be saved with an empty key field; the row then says "Needs a key" and opens the review sheet. "Copy from Password Store" lets the operator choose an existing entry; `muyad` copies it without the app seeing it (`keyFrom`, §7.1). Below the key: the switch "Keep usable while the Password Store is locked" (§9), and the line "Not passed to Pi agents: EXAMPLE_KEY" when names are known. If the vault entry is missing, the row says "The key is no longer in the Password Store. An older Muya may have removed it." and opens the review sheet.

**Start form and roles.** For Pi, the model list shows the ChatGPT models and then the custom ones by provider name. A provider that is not ready is listed with its reason and cannot be chosen. The role editor's Pi model becomes the same list, with free text still possible. A card shows "Pi", the provider's name and the model.

**Accessibility.** Every control has a label. States are written out, not only coloured.

## 9. Auth, secrets, security

- **Who may do what:** the app is the operator and may do everything (`docs/SYSTEM.md` §15.2). A verified tab agent may propose and list. A background agent may do neither, even with "all" tools attached. An unverified caller may do nothing.
- **Secrets:** key and header values live in the vault map of §6 and, while a grant lives, in `muyad`'s memory. Muya's own copies are erased when dropped; copies inside the HTTP library are not under its control. Rotation: edit the provider and enter the new key.
- **Subscription tokens:** a key or header value that contains `sk-ant-oat` is refused with an explanation, in `save`, `approve`, `test` and after a `keyFrom` copy. With it, Muya's own proxy would route requests through a plan credential, which §1.5 excludes.
- **Audit:** add, edit, enable, remove, approve, reject, propose, test and import each write one line to the audit files of the MCP gateway (30 days): time, action, provider id, changed field names, session of the proposer, whether `keyFrom` was used. No address, key, header value or note.
- **Logs:** one line per proxied request in Muya's debug log: run, provider id, status class, error code, bytes, duration. Never an address, header, key, prompt or answer.
- **Prompt injection:** a note or name from an agent is shown as plain text, cut, without control characters, below the address. It is never given to a model. Muya's auto-allow setting does not apply to proposals.

**When the vault locks**

| Event | Live runs | New runs, and messages to a closed agent |
|---|---|---|
| Lock after 15 minutes without input, or after sleep | go on | refused; with "Keep usable while the Password Store is locked" they start |
| The operator presses Lock, or "End all model access now" | their access ends at once; requests in progress are cut off; the card shows the sentence of §7.3 for `run_ended` after a lock | refused for every provider with a secret until the next unlock. A provider without a key can start again; switching it off stops that |
| Restart of `muyad` | end, as today | refused until the next unlock, with or without the option |

"Keep usable while the Password Store is locked" is a switch per provider, off by default. It is stored in the vault entry, so a changed JSON file cannot turn it on. With it, `muyad` keeps this provider's key in memory from an unlock until the operator presses Lock or "End all model access now", switches off, edits or removes the provider, or `muyad` ends. The helper text: "For agents that work while you are away. The key then stays in Muya's memory until you press Lock or End all model access now." The Lock button of the Password Store works only while it is unlocked; that is why the second button exists.

**Limit of the protection.** An unsandboxed program of the same user can edit Muya's plain JSON files: `agent-config.json`, `background-roles.json`, `background-agents.json` and Pi's `models.json`. **Some agents are such programs:** an agent in a tab, a background Claude agent that may change files, a Pi agent without limits, any agent that was given Muya's session or terminal tools (alone or with "all"), because these reach programs outside its sandbox, and any command the operator allowed outside the sandbox. They could plant a provider without a key, change the default model or change a role, and it would take effect when `muyad` starts again. This feature does not protect against that. Seals would not either in any way that counts: whoever can write these files can already read the same projects and send them anywhere. What holds even then:

- **A key goes only to the destination stored with it in the vault.** Neither the address, nor the format, nor the header names in the file can lead it elsewhere.
- **With the vault unlocked, a changed destination is refused.** While it is locked Muya cannot compare. A provider that needs a key is then refused as locked; one whose record was changed to "no key needed" would start and send its work, without any key, to the address in the file.

**What holds for a Pi agent in the sandboxed mode.** The files lie in Muya's state folder under `Library/Application Support`, which the sandbox profile denies to its shell commands for reading and writing (`native/crates/muya-core/src/background/sandbox.rs:9`). A probe on 2026-12-24 with stand-in files and the same file rules denied reading, writing and replacing all three state files, while a write in the project worked. AC-53 repeats it with the real profile. For Pi's file tools this PRD makes no statement of its own; it relies on the entry condition of §10. The statement does not cover an agent with session or terminal tools.

**Folder rule.** In the modes "auto" and "ask", and for every role that only reads, Pi refuses Muya's state folder, every folder in it and every folder above it as a work folder, because an agent may work freely in its own folder. The manager checks this with its own `state_dir`, not with the place of Pi's folder. In "bypass" the rule does not apply: such an agent may write anywhere, and today it may already work in the home folder.

**Threat model**

| Attacker | Attempt | What stops it |
|---|---|---|
| A Pi agent that wants the key | Reads files, its environment or the proxy's answers | The key is in none of them, and an exported copy is removed from the environment |
| A command of a Pi agent, or another program | Calls the proxy itself | The kernel names another process; the connection is closed |
| An agent that wants the operator to hand the key to it | Proposes a lookalike or loopback address | The sheet leads with the full address in ASCII form and its place in the network, warns for "this Mac", and never fills in a stored key |
| A web page in the operator's browser | Sends requests to the proxy | There is no network port |
| A provider that redirects | Sends key and prompt elsewhere | Redirects end the request |
| A changed name server answer | Sends an unencrypted key to the internet | Addresses are checked at every connect |

**What remains**

- A program that takes control of a Pi process itself can use that run's provider while it lives. A Pi agent can always use its own provider and so spend quota (R2).
- A copy of a key that the operator keeps elsewhere, such as in a client's configuration or a shell start file, is not protected by Muya. An agent may be able to read it there, and a background Claude agent also finds it in its environment if it is exported. After an import the page says: "Muya now has its own copy. Remove the old one if you no longer need it."
- With plain HTTP, any network that gives the name an internal address can receive the key (R15).
- A server that repeats the key in a successful answer would show it to the agent (R12).

## 10. Phases

Four phases, each shippable alone. No phase starts with a failing criterion of the one before. A phase closes only when its ignored tests have run and passed; the progress file holds the command and the result line of each. "0 tests run" is a failure.

**Entry condition for Phase 1.** The separate file-tool containment fix has landed, with its tests. It is not part of this PRD. The progress file names its commit.

**Early probe, optional.** Before or during Phase 1 the operator can write a `models.json` by hand into a throwaway Pi folder and make one streamed tool call and one Pi turn against the company proxy. The progress file then says "passed" or names what failed, nothing else. No phase waits for it.

**Release gate RG-1, outside the phases.** Only the operator can run it, once, after Phase 2: with a provider that has the address of the company's LLM proxy, checks 2, 3 and 4 of the test pass, and one Pi agent creates a file with a given text and runs one command with exit code 0. The line `RG-1` in `docs/prd-agent-model-providers.progress.md` says `not run`, `passed` or `failed: check <number>`, never the address. The phases go on while it says `not run`. The first release that shows the Configuration area is published only with `passed`, or when the operator waives it in that conversation.

## Phase 1 — Engine (no visible change)

- **Scope:** the fake provider and the stand-in Pi (§11.1); then AC-61, with the smallest listener that can answer it, and again on the finished proxy. Then records and vault map, proxy, `models.json`, model and engine resolution, environment rules, lock behaviour with `endAccess`, the RPC of §7.1 except test, import and the Claude switch (`approve` for providers changed outside Muya is included), a headless check.
- **Out of phase:** any page change. Without a provider nothing behaves differently.
- **Acceptance criteria for this phase (binary), by stable ID:** AC-1, AC-2, AC-3, AC-4, AC-5, AC-6, AC-7, AC-8, AC-9, AC-10, AC-11, AC-12, AC-13, AC-14, AC-15, AC-16, AC-17, AC-18, AC-19, AC-20, AC-21, AC-22, AC-23, AC-24, AC-49, AC-50, AC-51, AC-52, AC-53, AC-54, AC-55, AC-56, AC-57, AC-60, AC-61, AC-62, AC-64, AC-65, AC-69, AC-70, AC-71
- **If AC-61 fails.** Its test repeats the same turn with the fake provider's plain loopback address in `models.json`, without a grant. If that fails too, the fault lies in the fake provider or in a setting: repair it and go on. If only one of the socket's steps fails (connect, stream, stop, second turn) while the loopback turn passes, **Phase 1 stops**. The transport decision goes back to `software-architect` as a revision of this PRD. There is no second transport to switch to.

## Phase 2 — Configuration area

- **Scope:** the page, form, test, model choice in start form and roles, default model, removal in use, the review sheet for providers changed outside Muya or without a vault entry (with `approve` and `reject`), the Claude row and its switch, user documentation.
- **Out of phase:** import, proposals.
- **Acceptance criteria for this phase (binary), by stable ID:** AC-25, AC-26, AC-27, AC-28, AC-29, AC-30, AC-31, AC-32, AC-33, AC-34, AC-35, AC-36, AC-58, AC-59, AC-63, AC-66, AC-67, AC-68

## Phase 3 — Import

- **Scope:** §7.8 and its sheet.
- **Out of phase:** keeping an import in step with its source.
- **Acceptance criteria for this phase (binary), by stable ID:** AC-37, AC-38, AC-39, AC-40

## Phase 4 — Proposals from agents

- **Scope:** the two tools, proposals in the review sheet of Phase 2, notification, skill text.
- **Out of phase:** agents editing or removing providers.
- **Acceptance criteria for this phase (binary), by stable ID:** AC-41, AC-42, AC-43, AC-44, AC-45, AC-46

## 11. Acceptance criteria

All run under a throwaway `HOME` with their own sockets and the fake provider on loopback, unless a criterion says otherwise. "The sentinel" is the string `SENTINEL-KEY-4711`, stored as the provider's key. "Refused" means an error answer and unchanged files, compared byte by byte.

**Allowed edits in existing tests.** Assertions stay. Allowed are only: added fields in `Spec`, `Config` and `Launch` literals; the state folder of a harness moved to an own folder (`--state-dir "$WORK/state"` in `verify-background-agents.sh`, the same in `muyad/tests/background.rs`) with the paths that follow from it; the moved Connections rows (AC-36); and in Phase 4 the tool counts, positions and snapshots that two more tools change (`muya-tool-catalog/tests/catalog.rs`, `muya-mcp/tests/gateway.rs`, `muya-core/tests/snapshots/tools-list.json`).

### 11.1 Test rig

**Real programs.** Criteria marked *real Pi* need an installed Pi 1.11.0, those marked *real Claude* need Claude Code and no account. They are ignored tests. A missing variable fails the test, it never skips. From `native/`, with `PI_APP` set to the folder `app-1.11.0` of an installed Pi:

```
export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH
eval "$(bash scripts/ghostty-env.sh)"
cargo build --locked -p muyad --features test-hooks --bin muyad --bin model-provider-fixture
cargo build --locked -p muya-mcp --bin muya-ssh-mcp
target/debug/model-provider-fixture --scripted --port-file "$TMPDIR/model-port" --log "$TMPDIR/model-log" &
sleep 1; PORT=$(cat "$TMPDIR/model-port")
MUYA_TEST_PI="$PI_APP" cargo test -p muyad --features test-hooks --test model_providers_real -- --ignored --test-threads=1
MUYA_TEST_PI="$PI_APP" MUYA_TEST_AI="$PORT" cargo test -p muya-core --test background_pi -- --ignored --exact the_real_pi_asks_and_remembers
MUYA_TEST_PI="$PI_APP" MUYA_TEST_AI="$PORT" cargo test -p muyad --features test-hooks --test background -- --ignored --exact the_real_pi_uses_an_attached_tool
cargo test -p muyad --features test-hooks --test model_providers_claude -- --ignored --test-threads=1
kill %1
```

`PORT` belongs to a fake provider in scripted mode; `model_providers_real` and `model_providers_claude` start their own.

**The fake provider**, `model-provider-fixture`, listens on `127.0.0.1` with a port from the system.

| Argument | Meaning |
|---|---|
| `--port-file FILE` | The port is written here when it listens |
| `--log FILE` | JSON lines, see below |
| `--script FILE` | A JSON list of steps. The first unused step that fits a request answers it; a request without a step gets 599 |
| `--scripted` | Instead of `--script`: plays a model, see below |
| `--tls-cert FILE --tls-key FILE` | HTTPS with this certificate |

One step: `{"path": "/v1/chat/completions", "model": "example-model", "status": 200, "headers": {}, "events": ["…"], "body": "…", "repeat": 1, "delayMs": 200, "then": "end"}`. Only `path` is required. `events` are sent as server-sent events, `delayMs` apart, the whole list `repeat` times; `body` is sent in one piece. `then` is `end`, `hang` or `close`.

The log has one line per happening, each with `t` (milliseconds since 1970) and `conn` (number of the connection):

| `kind` | More fields | When |
|---|---|---|
| `open` | — | a connection was accepted |
| `request` | `method`, `path`, `headers`, `body` | a request was read in full |
| `event` | `n` | event number `n` was written |
| `bytes` | `total` | at most every 100 ms while an answer is written: bytes the socket has taken |
| `close` | `by`: `peer` or `self` | the connection ended |

**Scripted mode** speaks all three formats, streaming, and looks at the last message of a request. The table was derived from what the two existing real-Pi tests expect; where it differs from them, the tests are right:

| Last message | Answer |
|---|---|
| from the user, `TOOL NAME JSON` | a call of the tool `NAME` with the arguments `JSON` |
| a tool result | the text `tool said: ` and the result |
| anything else from the user | the text, then ` tools=` and the tool names of the request in alphabetical order, joined by commas, then ` users=` and the number of user messages |

**The stand-in Pi**, `pi_standin.mjs`, is copied to the place of Pi's `cli.js` inside a throwaway Pi folder, with a `package.json` that says `"type": "module"`. It needs a real Node of the version Muya asks for; without one the test fails. It speaks the RPC lines Muya reads today:

1. It loads each file given with `--extension` whose name is `model_fetch.js` and calls its default function with an object that has empty `on` and `registerTool`. So the shipped transport code is under test. It does not load the gate; it reports `{"type":"extension_ui_request","id":"g","method":"setStatus","statusKey":"muya-gate","statusText":"ready"}` itself.
2. To `get_state` it answers `{"id": …, "type":"response","command":"get_state","success":true,"data":{"model": …}}`. `model` has `provider`, `id`, `api` and `baseUrl` as found in `models.json` for the value of `--model`. A file `standin.json` beside it can replace single fields (`{"model": {"baseUrl": "…"}}`) or keep it silent (`{"state": "silent"}`).
3. To `prompt` it answers with `disposition: "started"`, sends `agent_start`, does what the first word of the message says, then sends `message_end` with the text and `agent_settled`. `abort` stops the request in progress. A closed stdin ends it.

| First word | What it does | Text of its answer |
|---|---|---|
| `RAW JSON` | sends `{method, path, headers, body}` through `fetch` to its base address. Options: `bodyBytes: N` pads the JSON body with spaces to exactly `N` bytes, made in the stand-in and not in the message; `times: N` sends `N` requests at once; `direct: true` writes `path` unchanged as an HTTP/1.1 request straight to the socket, from the same process | one `status=` for each request, in the order of the answers, then the first 300 characters of the last |
| `CHILD JSON` | the same from a child process of its own, straight to the socket | as `RAW`, or `closed` |
| `READ N` | asks for a stream and stops reading after `N` bytes. The stream stays open and unread, while later messages are handled, until `abort` or the end of the process | `paused`, sent when the `N` bytes have been read |
| `ENV NAME` | — | `set` or `not set`, never the value |
| any other text | asks the model with this text in the provider's format and offers a tool `bash`. If the model calls it, runs the command in the work folder and sends the result back, at most 3 times | the model's last text, or the error's sentence |

Beside itself it writes `standin.log`, JSON lines `{t, word, kind: "first-byte" | "done", status?, headers?}`, one `done` line for each request with the status and all headers of its answer, with `t` in milliseconds since 1970, so that its times can be compared with the fake provider's.

It is used by AC-1, AC-2, AC-4 to AC-12, AC-14, AC-15, AC-17, AC-20 to AC-22, AC-24, AC-30, AC-42, AC-43, AC-49, AC-52, AC-54, AC-55, AC-57, AC-64, AC-69, AC-71 and by `verify-model-providers.sh` (AC-25 to AC-29, AC-58, AC-68).

### 11.2 Criteria

**Retired ids, never used again:** 47 (now RG-1) and 48 (tested the removed seals). Numbers of the list are only positions; the ids are what counts.

**Phase 1**

1. **AC-1:** After `background.config.save` with the sentinel as key, `agent-config.json` has mode 0600 and does not contain the sentinel, and a run with that provider reaches the fake provider with `Authorization: Bearer SENTINEL-KEY-4711`.
2. **AC-2:** After a run that used the provider, a recursive search for the sentinel over the throwaway `HOME`, the state folder, all log files, every RPC answer and event recorded in the test, and the arguments and environment of the Pi process and its shell finds nothing.
3. **AC-3:** Neither `vault.list`, `list_secrets` nor `run_with_secrets` lists or resolves an entry of `model_providers`.
4. **AC-4:** For each of the six destination fields: after it was changed in `agent-config.json` on disk, `muyad` was restarted and the vault was unlocked, a start is refused with the `changed_outside` text. With the address changed to a second fake provider, that one has received no connection. With the vault still locked, the address changed and `auth` set to `none`, no request that the second fake provider receives contains the sentinel or a stored header value.
5. **AC-5:** A child process of the granted process, an unrelated process, and the granted process with the path of another provider each get no model answer, and the fake provider has received none of their requests. The granted process itself gets an answer. The three callers are `CHILD`, a program of the test, and `RAW` with `direct`.
6. **AC-6:** From the granted process, `GET /chat/completions`, `POST /models`, `POST /chat/completions/../models` (sent with `direct`, so that the path arrives unchanged) and a query other than `beta=true` are refused, and the fake provider has received none of them.
7. **AC-7:** A body whose `model` is not in the provider's list gets 403, and the fake provider has received nothing.
8. **AC-8:** When the fake provider answers 302 to a second listener, the caller gets 502 `redirect` and the second listener has received no connection.
9. **AC-9:** With a fake provider that sends one event every 200 ms, `READ 1` logs its `first-byte` earlier than the fake provider logs event 3.
10. **AC-10:** With a caller that stops reading a 50 MiB stream, the last `bytes` line of the fake provider 10 s later has a `total` below 8 MiB, and `muyad`'s resident memory has grown by less than 16 MiB.
11. **AC-11:** When the caller closes the connection in the middle of a stream, the fake provider sees its connection closed within 1 s.
12. **AC-12:** `RAW` with `bodyBytes` 33554433 (32 MiB + 1) gets 413, and with 33554432 it does not. With test limits of 1 s for both cases that follow: `RAW` with `times` 5 against a step that hangs logs five `done` lines, exactly one with status 429 and the answer header `retry-after: 1`, and four with 504; a single request to a silent upstream gets 504.
13. **AC-13:** With `HTTP_PROXY` and `HTTPS_PROXY` of the login shell pointing at a recording listener and `network: direct`, a run of the real Pi finishes and the listener has received no connection. *real Pi* With only `NO_PROXY=internal.example.test` in the login shell, `NO_PROXY` and `no_proxy` of the run are both `internal.example.test,muya.invalid`.
14. **AC-14:** With `network: auto`, `HTTPS_PROXY` pointing at a fake CONNECT proxy and a provider name that is not in `NO_PROXY`, the request arrives through that proxy; with `direct` the CONNECT proxy receives nothing; with `ALL_PROXY=socks5://127.0.0.1:1` alone the answer is 502 `proxy_unsupported`.
15. **AC-15:** A fake provider with a certificate from an untrusted authority gives `tls`. A test that hands the client the same authority as an extra root gets an answer. The dependency check `cargo tree -p muya-core -e features` shows that the client in use is built with `rustls-platform-verifier`.
16. **AC-16:** `background.config.save` refuses each of these: `http://` with an internet address, `http://` with an internal address and no `plainHttp`, `169.254.169.254`, an address with a user name or password, and an address whose query has a parameter from the credential name list.
17. **AC-17:** A key that contains `sk-ant-oat`, a header value that contains it, and a Password Store entry with it given as `keyFrom` are each refused with `SUBSCRIPTION_TOKEN` by `save`, and nothing of them is in `model_providers` afterwards.
18. **AC-18:** Given a provider named `!touch pwned $HOME` with a header value `$HOME!x`, after one run: `models.json` contains neither text, its `apiKey` equals `$MUYA_MODEL_RUN`, no file `pwned` exists, and the fake provider received the header value `$HOME!x`. *real Pi*
19. **AC-19:** Every id Muya gives out matches `muya-[a-z0-9-]{1,20}-[0-9a-f]{12}` and is not in Pi 1.11.0's list of known providers. After a provider was removed and one with the same name was added, the new id differs from the old one.
20. **AC-20:** A start with `muya-…/exam` when only `example-model` exists is refused before a process is started. A stand-in Pi that reports another provider, model, `api` or `baseUrl` than Muya wrote ends as `failed` before it receives the task, in each of the four cases; one that does not answer `get_state` ends as `failed` with "Pi did not say which model it uses."
21. **AC-21:** After an idle lock and without the option, a start and a message to a closed agent each return the existing locked message and no Pi process is started, while a run started before the lock finishes its next model request. With the option on, the same start and the same message reach the fake provider.
22. **AC-22:** A table test runs every combination of start (a model, Claude, Pi, nothing), saved engine (none, Claude, Pi), saved Pi model (none, built-in, custom) and default (custom, ChatGPT, lost), 108 with a role, and the 12 of start and default without a role. Each has the result of the first row of §7.7 that fits. Claude and ChatGPT are signed in and ChatGPT usage is 97%. "A model" is tried as `sonnet`, `openai/example-large`, and a `muya-` model; without a role and engine the second one goes to Claude, as today. In rows 4 to 9 no Claude process is started, in row 11 no process at all. Rows 7 and 9 with the ChatGPT default and no ChatGPT sign-in are refused with "Pi is not signed in. Sign in with ChatGPT on the Agents page first.", row 11 with "Choose a default model under Agents › Configuration."
23. **AC-23:** With no provider stored, the arguments and the environment of a Pi start equal those at `09f0462` plus the changes of the entry condition of §10, `models.json` is not created, `gate.js` is unchanged by this PRD, and the existing background test files pass with only the allowed edits listed above.
24. **AC-24:** When a run ends by close, by a crash of Pi and by an idle close, `testStatus` reports 0 grants within 1 s in each case. After `kill -9` of `muyad`, the old Pi process gets no model answer from the new one.
25. **AC-49:** An agent started with the default model A and closed, then sent a message after the default was changed to model B of another provider, sends its request to A's provider. Its record names A in full.
26. **AC-50:** For each refused row of the table in §7.7, an automatic start and a start that names Pi both return the text of that row, no process of any engine is started, and no agent record is added. This holds with Claude and ChatGPT both signed in.
27. **AC-51:** In each of the modes auto, ask and bypass, and with `bash_outside`, a shell command of the agent that connects to `model.sock` and sends a valid request gets no model answer, and the fake provider has logged no request from it. *real Pi*
28. **AC-52:** With the sentinel exported in the login environment as `EXAMPLE_KEY` and as `SECOND_NAME`, and only `EXAMPLE_KEY` in `envNames`: with the vault unlocked neither name is in the environment of a Pi run, custom or ChatGPT. After a restart of `muyad` with the vault locked, neither name is in the environment of a ChatGPT run. `PATH` listed in `envNames` stays.
29. **AC-53:** Inside the real sandbox profile, with the state folder where a release has it (`Library/Application Support/Muya` under the test's `HOME`), shell commands that read, write or replace `agent-config.json`, `background-roles.json`, `background-agents.json` and Pi's `models.json` each fail, while a write in the work folder succeeds. In the modes auto and ask, a Pi start with Muya's state folder, a folder in it or a folder above it as work folder is refused; in bypass the home folder is accepted as today. The tests of the entry condition of §10 pass. The same holds when a closed agent whose record holds such a folder is opened again.
30. **AC-54:** When the operator presses Lock during a stream, the fake provider sees its connection closed within 1 s, also with "Keep usable while the Password Store is locked" on, and a new start is refused with the locked message. After a restart of `muyad` with the option on, a start is refused until the vault was unlocked once.
31. **AC-55:** With `plainHttp` and a test resolver that answers `10.0.0.5` at save and a public address at the next connect, the request gets 502 `plain_http` and no connection is opened.
32. **AC-56:** `save` refuses with `BAD_FIELD` each header name `authorization`, `x-api-key`, `host`, `cookie`, `connection`, `transfer-encoding`, `proxy-authorization`, `x-forwarded-for`, and each header value with CR, LF or NUL.
33. **AC-57:** `save` with `keyFrom` sends the chosen entry's value to the fake provider. The RPC answer, the events and the log do not contain it, and the audit line says that `keyFrom` was used. The same call from a caller that is not the app is refused.
34. **AC-60:** `models.json` with an entry `fake` and a left-over entry `muya-old-000000000000`: after a start with a custom provider it holds `fake` unchanged and that provider; after the last provider was removed, a Pi start with a ChatGPT model leaves only `fake`.
35. **AC-61:** With the real Pi, for each of the three formats: a turn with one tool call finishes through the socket, its first text arrives before the fake provider has sent its last event, stopping the turn closes the provider's connection within 1 s, and a second turn after the first also works. The test names the step that failed (connect, stream, stop, second turn) and repeats the turn over plain loopback for comparison (§10). Without `MUYA_MODEL_SOCKET`, and with `HTTPS_PROXY` pointing at a recording listener, the turn fails and neither the fake provider nor the listener has received anything. *real Pi*
36. **AC-62:** With a `muya-` model and the engine Claude, a start by the app, a start by a tab agent, a role saved with that name as Claude model, and a message to a closed agent whose record holds this pair are each refused with "This model works only with Pi." and no process is started. A start that names only a `muya-` model, once with and once without a role, starts Pi.
37. **AC-64:** After an idle lock, with one run in the middle of a stream and one provider that stays usable: `background.config.endAccess` answers `{}`, the fake provider logs `close` within 1 s, `testStatus` reports 0 grants and 0 held keys, and a new start with either provider is refused with the locked message. Called while the vault is unlocked, it also locks it.
38. **AC-65:** The two existing ignored tests `the_real_pi_asks_and_remembers` and `the_real_pi_uses_an_attached_tool` pass against the fake provider in scripted mode, with only the allowed edits. *real Pi*
39. **AC-69:** With a vault entry, for each of scheme, host and port: `save` that changes it without a new key, and with a new key but without a value for one of the `headerNames`, gets `KEY_REQUIRED` and changes nothing; with both it succeeds. After `agent-config.json` was edited on disk to the address of a second fake provider, `muyad` restarted and the vault unlocked, `approve` with only `id`, `shown` and `place` gets `KEY_REQUIRED`. Without a vault entry, `save` of a new provider without a key succeeds and answers `needs_key`; a rename and a change of its host, both without a key, succeed and leave it `needs_key`; a start with it is refused with the text of §7.7. In all cases without a success that includes a key, no fake provider has received anything.
40. **AC-70:** With a custom provider that lists the ids `m1` and `fake/m1`, a signed-in `fake` provider in `models.json` that lists `m1`, and no grant: a Pi start with the model `m1` and one with `fake/m1` both reach `fake`. *real Pi*
41. **AC-71:** With the vault locked and a stored provider that has a key: `save` that changes the host, the path, or the host together with `auth: none` and empty `headerNames`, each with and without a new key, gets `VAULT_LOCKED`; `agent-config.json` and the vault file stay byte-identical, and no fake provider receives anything. A change of the display name alone succeeds. After the unlock, a run reaches the old address with the old key.

**Phase 2**

42. **AC-25:** In the real app, adding the fake provider by hand, testing it, making it the default and starting an agent with it ends with the text `FAKE-REPLY-1` of the fake provider on the card, and the script has written two screenshot files, one dark and one light. *verify-model-providers.sh*
43. **AC-26:** For each of these behaviours of the fake provider the test's event carries the text of §7.4: connection refused, untrusted certificate, 401, 404, 302, an HTML page, 429, 500, no streaming, another format, no tool call.
44. **AC-27:** When the fake provider answers 400 naming `max_tokens`, the result offers `max_completion_tokens`, and after one click the test passes and the saved `compat` holds the new value.
45. **AC-28:** The fake provider receives no request from opening the page, opening the form, typing in it or saving; it receives requests after a click on Test or "Load models".
46. **AC-29:** Removing a provider that a running agent uses answers `IN_USE` with the agent's name and removes nothing. With `closeAgents` the agent is closed, its grant is gone, and provider and vault entry are gone when the answer arrives. Switching it off needs no `closeAgents` and cuts a running stream within 1 s.
47. **AC-30:** A message to a closed agent whose provider was removed answers that the model no longer exists, and no request reaches any other provider.
48. **AC-31:** A change of host in the form without a key is refused. A change of the display name alone needs no key and no unlocked vault. A change of the path alone keeps the stored key.
49. **AC-32:** The form shows an empty key field for a stored provider, and `background.config.get` contains no field with the key, a part of it or its length.
50. **AC-33:** With `project_rules` off and a stand-in `claude` that is signed in only when `--settings` names a file with an `apiKeyHelper`, the row shows "Signed in through your Claude Code settings" and the switch. A run's `--setting-sources` value is empty with the switch on and off. Only with the switch on does its `--settings` file hold the helper; the file has mode 0600, no argument of the process contains the helper's text, and the file is gone after the run.
51. **AC-34:** Given the real `claude`, a throwaway `HOME` and a user setting whose `env` holds the address of a fake Anthropic server and the token `dummy-token`: with the switch on, a background run sends at least one request with that token to that server; with the switch off, it sends none. *real Claude*
52. **AC-35:** The Claude block contains the sentence "Claude plans work through Claude Code. Pi can use Claude only with an API key."
53. **AC-36:** The existing `verify-background-agents.sh` passes. Changed are only the steps that reach the moved Connections rows and the state folder, now `--state-dir "$WORK/state"`.
54. **AC-58:** Check 4 of an unsaved draft passes against the fake provider, and `agent-config.json`, `models.json` and Pi's sessions folder are byte-identical afterwards and the test's folder is gone. A draft with another host than the stored provider and no key is refused, and that host receives nothing.
55. **AC-59:** With the switch on, a user setting that holds a start hook which creates a file, an allow rule for `Bash` and a sandbox exception: a Planner and a Recheck run have exactly one `--settings` argument, whose file holds the same sandbox object as the argument with the switch off, and the hook's file does not exist after a run with the real `claude`. *second half: real Claude*
56. **AC-63:** A project folder whose `.claude/settings.json` sets `ANTHROPIC_BASE_URL` to a second fake server and has a start hook that creates a file. With the switch on and project rules on, a start and a message to a closed agent are refused with the text of §7.9 and no process is started. With the switch on and project rules off, the run's request reaches the first fake server. In all cases the second server has logged no connection and the hook's file does not exist. *second half: real Claude*
57. **AC-66:** The answers of `get`, `models` and `place` and the events of a test equal the example files in `config-rpc/` after ids, `rev`, times and ports are replaced by fixed values, and the Swift unit tests of the page read the same files.
58. **AC-67:** With Recheck saved with `openai/example-large` and no engine, choosing a custom default shows "This also replaces the model saved in: Recheck." before anything is changed. Without such a role the sentence is absent. With a second role that has a custom model of its own, the sentence does not name it. The dialog's first sentence is the one of §7.7.
59. **AC-68:** In the real app, after an idle lock and with an agent in the middle of a stream, "End all model access now" is enabled; one click and its confirmation make the fake provider log `close`, and the card shows the sentence for the locked store from §7.3. *verify-model-providers.sh*

**Phase 3**

60. **AC-37:** From fixture files of the three clients, the import returns exactly the expected drafts and the expected skipped entries with reasons, in the form of the example in §7.1, for both opencode layouts and a file with comments. A file whose content is none of the known layouts is reported as "format not recognised", a missing file as "nothing found".
61. **AC-38:** With literal keys in all three fixture files, no key appears in the RPC answer, the log, the audit file or the vault. All imported drafts have the state `needs_key` after saving without a key, and `envNames` holds the variable names of the fixtures.
62. **AC-39:** A project folder with its own `opencode.json`, `.codex/config.toml` and `.claude/settings.json` contributes nothing to the import, and neither does a `{file:…}` target, whose access time and content stay unchanged.
63. **AC-40:** The three client files are byte-identical after an import.

**Phase 4**

64. **AC-41:** A proposal from a verified tab agent is stored as `pending`. During the 10 s after it, with auto-allow switched on, it stays pending, the proposed host receives no connection, and the counting resolver of the `test-hooks` build has counted no lookup. After a click on "Review" it has counted at least one.
65. **AC-42:** A start with a model of a pending provider is refused.
66. **AC-43:** `background.config.approve` with an older `rev`, or with a `place` that differs from what the host resolves to now, answers `CHANGED` and leaves it pending. With current values and a key, a run works.
67. **AC-44:** A background agent started with the tools `all` gets `FORBIDDEN` for both provider tools and does not see them in its tool list. An unverified caller is refused.
68. **AC-45:** For each prefix of the list in §7.2, a proposal with such a value in any argument is refused, and that value is in no file, log or answer.
69. **AC-46:** The first 45 tools of the tool list are byte-identical to the golden file, and the two new tools are the last of Muya's own tools before the gateway tools. Both are in the group `sessions`; `model_provider_list` is marked as reading only, `model_provider_propose` as neither reading only nor destructive.

## 12. Risk register

| # | Risk | Severity | Likelihood | Mitigation | Owner | Trigger to revisit |
|---|---|---|---|---|---|---|
| R1 | An agent gets a provider key from Muya | CRITICAL | LOW | Key never leaves `muyad` except to the approved address (D1, D15); exported copies are removed from Pi's environment (D20); other copies are named in §9; AC-1, AC-2, AC-52 | `backend-developer` | Any new way for a key to reach Pi |
| R2 | An agent spends quota with its own provider, or a program that controls a Pi process does | MED | MED | One provider, listed models, fixed path, one process, limits; request log | `backend-developer` | Usage the operator cannot explain |
| R3 | The operator approves a phishing address | HIGH | LOW | Address first, network place, no stored key offered, `rev` and place checked again (D12) | `frontend-developer` | A proposal approved by mistake |
| R4 | The company proxy differs from what Pi sends | HIGH | MED | Test with Pi itself, explicit compat (D8), early probe, RG-1 | `qa-eval-developer` | RG-1 fails with a field §7.5 lacks |
| R5 | The company proxy does not stream | HIGH | LOW | The test says so. Muya does not imitate streaming | `software-architect` | RG-1 or the early probe fails at check 2 |
| R6 | Work without the operator stops when the vault locks | MED | MED | The option of D3; the refusal names the reason; refusals counted in the log | `software-architect` | Many refusals although the option exists |
| R7 | A Pi update changes `models.json`, model matching, extensions or the use of `fetch` | HIGH | MED | Pinned version, `get_state` check, AC-18 and AC-61 with the real Pi before each change of the pin; `.invalid` fails closed | `backend-developer` | Change of the Pi version |
| R8 | The company network needs a proxy Muya does not find (automatic configuration file) | MED | MED | Login shell variables (D6); the test names the route used | `devops-engineer` | A user with only a system-wide proxy file |
| R9 | An installed Muya or classic Muya 4 that is older than the new vault map writes the vault and drops the keys | MED | MED | The page says why the key is gone; the key is entered with a new review (§6, §13). Never a wrong key | `backend-developer` | Two builds of different age are used side by side for long |
| R10 | The sign-in fields taken from the user's settings send background Claude to a gateway the operator forgot | LOW | LOW | Off by default; the row names the host (D10) | `frontend-developer` | A new field is added to §7.9 |
| R11 | Claude Code makes `--bare` the default of `-p`; it ignores the plan sign-in | HIGH | MED | AC-34 and the live test of the Claude engine before each release | `qa-eval-developer` | Release notes of Claude Code |
| R12 | A server repeats the key in a normal answer | MED | LOW | Error bodies are cleaned; normal answers are not. The server was approved by the operator | `software-architect` | A server that does it |
| R13 | The reading of "by means of Claude, Codex, opencode" is wrong | MED | LOW | Both readings are built (AS1) | `project-manager` | The operator says otherwise |
| R14 | An imported or typed model has wrong limits, and long work fails | MED | MED | Editable values, taken from the server's list when it gives them | `frontend-developer` | Context errors on cards |
| R17 | Anthropic's terms ask that a product not restrict a sign-in method of Claude Code; settings-based sign-ins need a switch here | MED | LOW | Helper, token and gateway address are all supported (§7.9); the row names the switch as soon as such a sign-in is found | `software-architect` | Wording of the terms changes, or a sign-in field is missing in §7.9 |
| R18 | Providers are generic and need more settings than one fixed for the company proxy | LOW | MED | Import and test fill in most of them | `frontend-developer` | RG-1 needs values the operator cannot know |
| R15 | Plain HTTP inside the company exposes the key; any network that gives the name an internal address can receive it | MED | LOW | Refused unless the operator ticks it, and checked at every connect (D5) | `software-architect` | — |
| R19 | An agent or program outside the sandbox plants a provider without a key, or changes the default, and work goes to an address the operator did not choose | HIGH | LOW | Stated in §9; keys stay bound to their destination (D15); the page names every provider and its host. Such a program could send the same files itself | `software-architect` | The operator asks for protection against such agents, or an agent does it |
| R20 | Anthropic does not count the use of a plan's API credits in Pi as normal API use | LOW | LOW | Only Console keys are accepted, plan tokens are refused (D9) | `software-architect` | A statement by Anthropic |
| R21 | The socket does not work in the real Pi | MED | LOW | AC-61 comes first; Phase 1 stops and the decision is taken again (§10) | `software-architect` | A socket step of AC-61 fails |

## 12.5 Failure modes and recovery

| Component | Failure | Symptom | Detection | Recovery | Impact |
|---|---|---|---|---|---|
| Provider | down, timeout, 5xx | Card shows the text; Pi retries up to 3 times | log line `unreachable` or `timeout` | Send a message again; other providers are not affected | this provider's agents wait or fail |
| Provider | 401 | "The server refused the sign-in" | log, card | Edit, enter the new key | blocked until then |
| Provider | 429 | Pi waits as `retry-after` says | log | automatic | slower |
| Provider | an answer in another format | Pi's error on the card | test, card | compat settings | blocked for this model |
| Vault | locked after idle time | start refused, unless the provider stays usable | answer text | Unlock | new runs blocked, running ones continue |
| Vault | locked by the operator | runs lose access at once | card text | Unlock, send a message again | all custom providers with a key |
| Vault | entry dropped by an older build | `needs_key` with the reason | page | Review the address, enter the key | blocked until then |
| `agent-config.json` | unreadable | set aside as `.unreadable`, empty list, `defaultLost` | page and log | Add again and choose a default; keys of unknown ids stay in the vault until removed there | row 11 of §7.7 is refused until then; rows 1 to 5 work, except with a provider that is gone |
| Model socket | cannot be opened | start refused with `proxy_unavailable` | log | next start tries again | Pi with custom models only |
| `muyad` | restart | runs end, as today | card "Interrupted" | next message reopens with a new grant, after an unlock if the provider has a key | as today |
| Pi | picks another model | agent ends before its first task | `get_state` check | fix the model name | this agent |
| Company HTTP proxy | unreachable | `unreachable`, the text names the route | test | `direct`, or fix the shell setting | this provider |

## 13. Edge cases and error handling

| Case | Behaviour |
|---|---|
| Two windows edit one provider | `save` carries the `rev` of the version shown; the second gets `CHANGED` |
| Double click on Save | The second call has an old `rev` and changes nothing |
| Vault write works, file write fails | The vault entry is taken back. If that fails too, the entry has no provider and is never used; the next save of that id replaces it |
| The operator edits name or models while an agent runs | Allowed. The running agent keeps the list it started with |
| The operator edits address, format, header or key while an agent runs | `IN_USE`, with "Close them and save" |
| Model removed that a role uses | Allowed. The role row shows "model missing", and a start is refused with that reason |
| Remove while the vault is locked | A provider with a key: `VAULT_LOCKED`, because its key could not be deleted. Switching it off needs no vault, never answers `IN_USE` and ends all access at once. A provider without a key can be removed |
| Default model's provider removed | The default stays and is shown as "model missing". Automatic starts are refused until the operator chooses another default, so work never moves to another vendor by itself. The remove dialog says so and offers the choice |
| `agent-config.json` unreadable, or made by a newer Muya | It cannot be known whether the default was a custom one. The default is `lost`: row 11 of §7.7 refuses with "Choose a default model under Agents › Configuration." Rows 1 to 5 work: a named model, Claude by name or by the role, and a model the operator saved together with the engine Pi or as a custom one |
| A start or role holds a model name that is not in Pi's catalog, bare (`example-model`) or with a provider in front (`openai/example-model`), and a custom provider lists exactly this text as an id | Pi can pick the custom one, the run has no grant, and the request fails without leaving the Mac. The role needs the full `muya-` name; the role editor offers it |
| Provider without key (`auth: none`, no headers), such as a local server | Works without a vault |
| No Password Store yet | The form offers to set it up; without it only `auth: none` can be saved |
| 64 providers, 64 models each | The limit. More is refused with the number |
| Model id with characters outside the allowed set | Refused with the character named |
| Disk full | The old file stays; the error is shown |
| ChatGPT sign-in removed while a custom model is the default | No effect on custom models |

**Migration.** None. Without `agent-config.json` everything behaves as in 5.0.26. The first change creates the file; the vault gets the new field with the first key.

**Older builds beside this one, and downgrade.** An older Muya 5 ignores `agent-config.json`, so its automatic starts choose between Claude and ChatGPT as before: a custom default has no effect there. An older `muyad`, or an installed classic Muya 4 from before the new map, drops the map with its next write to the shared vault file. This can happen in daily use, not only after a downgrade. The providers then show `needs_key` with the reason. A role or agent with a `muya-` model fails in the older version, because nothing answers for `muya.invalid`; no request leaves the Mac.

## 14. Performance and cost budget

| Metric | Target | Hard cap | Measured by |
|---|---|---|---|
| Time the proxy adds to the first byte, p50 | 5 ms | 20 ms | fake provider, 1000 requests |
| The same, p99 | 20 ms | 50 ms | fake provider |
| Memory per open answer | 256 KiB | 1 MiB | AC-10 |
| Memory for a request body, held while the model name is checked | 1 MiB | 32 MiB, and 256 MiB for all together (more: 429) | log |
| Parallel requests | 6 agents, 1 each | 24 | AC-12 |
| Start of an agent, extra time | 50 ms | 500 ms | log |
| Test, tokens used (check 3 needs a long prefix to see caching) | 12,000 | 25,000 | usage in the answers |
| `agent-config.json` | 20 KiB | 2 MiB | file size |

Today 6 agents can run. The limit of 24 requests is four times that and is a constant. A hundred times the load is 600 streams: tasks and sockets carry that, and the first thing to change would be the limits per run. Cost lies with the provider; Muya shows tokens per agent as today and no prices.

## 15. Out of scope

- **Amazon Bedrock, Google Vertex and Microsoft Foundry in Pi.** Bedrock signs each request with AWS credentials, which the header-setting proxy cannot do, so the credentials would have to reach Pi (D13). Claude on these clouds works through the `claude` engine where Claude Code is set up for it. A later PRD can add signing to the proxy.
- **Google's own API format.** Same proxy, another fixed path. Later, on demand.
- **Custom providers for Pi in terminal tabs, for schedules and for Classic.**
- **Prices, budgets and usage limits per provider.**
- **Automatic fallback from one provider to another.** Deliberately absent (D11, D18).
- **Linked billing and workload identity with Anthropic.** They need a contract or an administrator setup.
- **An encrypted copy of providers for another Mac.**

## 15.5 Decision log

All decided by `software-architect`.

| # | Decision | Options refuted | Why this one | AC |
|---|---|---|---|---|
| D1 | A proxy in `muyad` adds the key; Pi never has it | The five others of §3.5 | The only one where no permission mode shows the key | AC-1, AC-2 |
| D2 | The proxy listens on a Unix socket and accepts only the process it started, named by the kernel. An own Pi extension, `model_fetch.js`, leads Pi's requests there | *Loopback port with a token per run*: another process of the same user can read the token and use that run's provider, a browser can reach the port, and a proxy setting of the shell can catch the traffic. *The same as a prepared second transport*: two contracts and two sets of criteria, and any fault would switch to the weaker one without a decision. *The code inside `gate.js`*: mixes a safety rule with transport and changes runs without a custom model. *A Pi folder per run*: the ChatGPT sign-in there is renewed on use, and copies would sign each other out. *Token over an inherited descriptor*: still a secret in Pi's memory, with the same port | Pi's source allows it: its OpenAI and Anthropic clients take the global `fetch` when a request is made, no caller sets another one, and Pi keeps a `fetch` that an extension has replaced (`core/http-dispatcher.js`). A probe in plain Node showed streaming, stopping and the kernel's process id, and a child process had another id. Not tried in Pi itself: AS10, AC-61 | AC-5, AC-24, AC-51, AC-61 |
| D3 | The key is read when a run starts. After an idle lock new runs are refused, unless the operator allowed this provider to stay usable. Pressing Lock ends all access | *Always refuse*: work without the operator stops 15 minutes after they leave. *Always keep keys after the first unlock*: takes the meaning from the lock for every key without a choice. *Hold the key per agent until it is closed*: agents that a tab agent starts later would still fail. *A keychain item without a prompt*: a second store with weaker rules. *Wait for the unlock*: an agent that hangs without saying why | The operator decides per key, once. Lock keeps its meaning as "stop now", and "End all model access now" gives the same while the store is already locked | AC-21, AC-54, AC-64 |
| D4 | `hyper` server, with the HTTP client crate of the MCP gateway | *Own HTTP parser*: request smuggling is a solved problem in `hyper`. *`axum`*: a framework for one route. *`reqwest` 0.12*: does not trust company authorities. *A separate helper process*: one more signed service that holds keys | No new package in the lock file. The macOS trust store | AC-6, AC-9, AC-15 |
| D5 | Address rules of the MCP gateway, checked at every connect, plus plain HTTP inside the company only with a tick | *HTTPS only*: an internal proxy without TLS would be unusable. *HTTP everywhere*: the key would cross the internet readable. *Check only when saving*: a name can point elsewhere later | Internal addresses are the purpose of this feature, so they are allowed; the operator decides about encryption | AC-8, AC-16, AC-55 |
| D6 | Follow the login shell's HTTP proxy variables, with a switch to go direct; no SOCKS | *Never use one* (as the MCP gateway): fails on networks without direct internet access. *System settings and automatic configuration files*: a script engine for a case nobody has reported | Same behaviour as the CLIs. TLS runs through the proxy, so it does not see the key | AC-14 |
| D7 | Ids `muya-<slug>-<12 hex>`, fixed; exact match checked by Muya, then compared with Pi | *The operator's own id*: could equal a built-in id, and Pi would then use the ChatGPT sign-in for the new address. *Random only*: unreadable for agents that must type it. *Short ids with a list of used ones*: one more thing to keep | The three known traps are closed: collision, reuse, partial names | AC-19, AC-20 |
| D8 | Compat settings are explicit, a test finds the wrong ones | *Leave it to Pi*: it sees no real address. *Show Pi the real host name*: a missing `fetch` replacement would then reach the real server without a key instead of failing. *Rewrite requests in the proxy*: two places that know vendor quirks | The operator sees and controls the difference | AC-26, AC-27 |
| D9 | Claude in Pi with a Console key or an Anthropic-format gateway, through the same form; plan tokens refused in keys and header values | *An own form for Anthropic*: the same fields twice. *Override Pi's built-in `anthropic`*: brings its model table, but also its other ways to sign in | One form, one path, and the fixed constraint is enforced by code. The Console preset takes its model list from the server | AC-17 |
| D10 | The Claude status uses the inputs of a run; a switch passes on the sign-in fields of the user's settings, and only those (§7.9) | *Load all user settings*: hooks and permission rules of the user would act in background agents, read-only roles included. *Load them with hooks switched off*: allow rules and sandbox exceptions remain. *Only `apiKeyHelper` and address*: users whose token stands in the settings stay locked out. *Together with project rules*: a project's settings can override the fields. *Leave it*: Enterprise users see "Signed in" and get failures | Probed on 2026-12-24 with dummy values: helper and address through `--settings`, and address and token through the environment, each reached the fake server without user settings. With project rules the switch is refused | AC-33, AC-34, AC-59, AC-63 |
| D11 | An explicit default model, and no fallback between providers or engines | *First provider in the list*: adding one would silently move work. *Fall back when one fails*: code would go to a vendor the operator did not choose for it | Where data goes is the operator's decision. A refused start is the smaller harm | AC-22, AC-30, AC-50 |
| D12 | A proposal never contains a key or a stored secret's name, causes no network traffic, and is approved against its `rev` | *The agent names a stored secret*, as for MCP servers: one careless click would send it to an address the agent chose. *Approve in the chat*: the agent sees and could imitate it. *Import only*: the locked intent includes agents | The operator's typing of the key is the strongest approval there is | AC-41 to AC-45 |
| D13 | Bedrock is not in this release | *Credentials in Pi's environment*: breaks D1. *Signing in the proxy now*: a second credential type with its own renewal, before the first is proven | The `claude` engine covers Claude on Bedrock | — |
| D14 | Import copies structure and variable names, never a key | *Copy literal keys*: gives a key a second home without a decision. *Live link to the client's file*: a file others write would redirect a stored key | The key is entered once, knowingly | AC-38 |
| D15 | The approved destination is stored with the key in the vault, and the proxy uses that one. The JSON files are not protected | *Seal every record with a key of `muyad`*: covers one of four plain files, needs a byte format and a second key that must last for years, and stops only a program that can already read and send the files itself. *Default model and every provider in the vault, no custom run before the first unlock*: the same gain, and local servers without a key would need a Password Store. *All records in the vault*: the page would wait for an unlock after each start | Protects what a program cannot get in another way: the key. Seals would help only against agents that reach programs outside the sandbox, and those can send the files themselves (§9). For sandboxed agents this rests on the folder rule and on the entry condition of §10 | AC-4, AC-53 |
| D16 | Removing or redirecting a provider in use needs "close them"; switching off acts at once | *Let them run*: a leaked key would stay in use. *End them silently on removal*: lost work without a reason | Nothing ends by surprise, and the switch is the fast stop | AC-29 |
| D17 | "Agents \| Configuration" on the Agents page | *In Settings*: the operator asked for it under Agents. *A longer single page*: lists of agents and settings compete for space | As asked | AC-25 |
| D18 | A custom default pins automatic starts to Pi and overrides a built-in model saved in a role; an unusable custom model refuses (§7.7) | *Move to Claude and say so on the card*: the note comes after the code was sent. *Pin only roles that prefer Pi*: Planner, Worker and Verifier try Claude first and would ignore the default. *Fall back to ChatGPT*: breaks D11. *Let a role's saved built-in model win*: it was saved before the default existed, and work would go to OpenAI unnoticed | One rule for start form, roles and tab agents. Setting the role's engine to Pi keeps its model, and the page names the roles | AC-22, AC-50, AC-62, AC-67 |
| D19 | The resolved custom model is written to the agent's record at the first start | *Resolve again at each reopen*: a changed default would move an old conversation, with its content, to another provider | The card, the record and the traffic name the same provider | AC-49 |
| D20 | Exported copies of a key are removed from Pi's environment by name and by value | *By name only*: misses keys entered by hand. *By value only*: needs an unlocked vault. *An environment with a fixed list of names*: breaks tools that need the user's variables | Each rule covers the gap of the other | AC-52 |

**Dissent kept.** D2 ties Muya to the way Pi finds `fetch`. If a Pi update changes it, requests fail closed, AC-61 shows it before the pin moves, and the transport is decided again.

**One-way doors:** the id format, the vault map, and the meaning of an empty model in a record. Everything else can change without touching stored data.

**Pre-mortem, one year at 100 times the use.** Most likely causes: the company proxy changed a field (R4: test button and compat); a Pi update changed name matching or `fetch` (R7: `get_state`, AC-61); operators found starts refused and named Claude by hand (R6: the refusal names the reason and the place to fix it). **After ten years:** Pi is gone (the proxy and records know nothing of Pi; only `models.json`, the `fetch` part and the compat names are replaced); an API format was retired (one fixed path per format, added beside the old one); keys cannot be rotated (they can, in the form); nobody knows the feature (§16.5).

## 16. Production-readiness checklist

- [x] Intent Lock present, dated; its derived Failure row revised (AS11)
- [x] Risk register with mitigation and an agent as owner
- [x] Failure modes for every external dependency and critical part
- [x] Use cases with personas
- [x] `SYSTEM.md` references checked (§15.9 was added for this PRD)
- [x] Research claims have a source
- [x] Compliance rows
- [x] Threat model
- [x] Budgets with numbers
- [x] No effort estimates
- [x] Downgrade described; no breaking change
- [x] Decision log with refuted options
- [x] §16.5, §16.7 and §17.5 filled
- [x] Open questions owned by agents
- [x] Removal semantics defined (D16)

## 16.5 Longevity and 10-year operation

| Concern | This PRD's answer |
|---|---|
| Dependency lifecycle | `hyper` and the HTTP client are shared with the MCP gateway and move with it. Pi is pinned; AC-18, AC-20, AC-61 and AC-65 run before its version changes |
| Upgrade path | Records depend on Pi in one point: `compat` uses Pi's field names. If Pi renames one, the step that writes `models.json` maps the old name to the new one |
| Schema and data | `schema` number; a newer file is shown and not overwritten; unknown fields in a known schema are ignored |
| Key and certificate rotation | Keys: in the form. Certificates: the Mac's trust store. Access of a run: new for each process |
| Backward compatibility | Tools and RPC only gain fields. Provider ids stay valid as long as the provider exists |
| Formats of the three clients | They change without notice. The import reports "format not recognised"; adding by hand and proposals do not depend on them |
| Vendor exit | Any provider can be replaced by another of the same format. Without Pi, another engine can use the same proxy |
| Capacity | 64 providers with 64 models; 24 parallel requests. The first limit reached is the number of agents (6) |
| Operator handover | A "Model providers" section in the user documentation: add, rotate, remove, what the test texts mean. `docs/SYSTEM.md` §15.9 for engineers |
| Observability | Own log lines and audit records, no outside service |

## 16.7 Golden path

The operator has Pi installed and no ChatGPT sign-in. On Agents › Configuration they add a provider with the address of the fake server, its key and the model `example-model`, click Test and see four checks passed, and save. They accept it as Pi's default model. They then ask the Claude Code agent in a tab to hand a small task to a background agent with the role Recheck. `muyad` (`docs/SYSTEM.md` §15.1) starts Pi, Pi sends its request to the model socket, the kernel confirms that it is this Pi, and the fake server receives the real key and streams a tool call and a final text. The card shows "Recheck · Pi · example-model" and that text, the tab agent reads the same text over MCP, and a search for the key over the home folder, logs and Pi's environment finds nothing.

## 17. Open questions

1. **Does the company proxy need a compat setting that §7.5 lacks?** Owner: `qa-eval-developer`, through the early probe or RG-1. Status: open; does not block any phase. Default: the values of §7.5.
2. **Does Claude Code offer a way to load only sign-in settings?** Answered on 2026-12-24 by a probe: yes, by passing the fields of §7.9. Closed. AC-34 and AC-59 confirm it for real runs.
3. **Which hosts are in the table of known starting values?** Owner: `backend-developer`, from Pi's own list for the pinned version. Status: open. Default: an empty table.

## 17.5 Assumption register

| # | Assumption | Why | What would prove it wrong | Risk |
|---|---|---|---|---|
| AS1 | "By means of Claude, Codex, opencode" means both importing what those tools have and letting an agent in one propose a provider | Both fit the words, and they serve different moments | The operator describes a third way | R13 |
| AS2 | Scope is background agents with the ready-made roles, not Pi in tabs | The request names the Agents page | The operator asks for tabs | R13 |
| AS3 | The company proxy speaks OpenAI's chat completions, responses or Anthropic's format, streams, and takes a bearer or `x-api-key` key | The operator called it an OpenAI-compatible proxy; Pi always streams | Early probe, RG-1 | R4, R5 |
| AS4 | It is reachable directly or through the login shell's proxy variables, and its certificate is trusted in the Mac's keychain | The CLIs on the same Mac work this way | RG-1 fails at check 2 | R8 |
| AS5 | Refusing new runs after an idle lock is acceptable as the starting value, because the operator can allow a provider to stay usable | Same rule as for SSH and operations; the choice is per provider | Frequent refusals in the log | R6 |
| AS6 | `claude -p` treats setting sources as `claude auth status` does | Probed on 2026-12-24 with Claude Code 2.1.358: without user settings no request was sent, with them one was | AC-34 | R11 |
| AS8 | Providers are generic: the company proxy is entered like any other, and its name and address stay out of the repository | The repository is shared; other users have other proxies | The operator wants it built in | R18 |
| AS9 | A default-off switch for user settings does not count as restricting a sign-in method of Claude Code | The method stays available and is offered where it is needed | A statement by Anthropic | R17 |
| AS7 | A Console API key from a plan's API credits counts as normal API use in Pi | The credits are described for "your own applications and agents"; Pi is not named | A statement by Anthropic | R20 |
| AS10 | Pi's bundled program behaves like its source: a `fetch` replaced by an extension is used for all requests of the three formats | Read in the source of 1.11.0; the socket part was tried in plain Node only | AC-61 | R21 |
| AS11 | "No agent can change a provider without the operator" means: not through Muya's provider tools, and not by a shell command inside the sandbox. For the file tools of a sandboxed Pi agent it rests on the entry condition of §10. It does not cover agents that reach programs outside the sandbox (§9) | The sentence stands in the task given to the author, not in the operator's own words; such an agent can do the same harm without Muya's files | The operator asks that Muya guards its files against such agents too | R19 |

## 18. Appendix — research log

All accessed 2026-12-24.

- Pi 1.11.0, npm package `@earendil-works/pi-coding-agent`, read and not executed: `docs/models.md` and `docs/models-configuration.md` (fields, order of credentials); `core/resolve-config-value.js` (`!`, `$NAME`, `$$`, `$!`); `core/model-resolver.js` (partial name matching, "Using custom model id"); `core/http-dispatcher.js` (proxy variables, 300 s limits); `pi-ai/dist/api/openai-completions.js` (settings guessed from the address); `pi-ai/dist/api/anthropic-messages.js` (`sk-ant-oat` handling).
- [Claude Code legal page](https://code.claude.com/docs/en/legal-and-compliance), [Agent SDK overview](https://code.claude.com/docs/en/agent-sdk/overview) — the fixed constraint.
- [API credits for subscribers](https://platform.claude.com/docs/en/about-claude/api-credits-for-subscribers) — Max, Ultra and Team include credits spent with a Console key.
- [Headless mode](https://code.claude.com/docs/en/headless) — `--bare` is to become the default of `-p`.
- [Gateway connection](https://code.claude.com/docs/en/llm-gateway-connect), [gateway protocol](https://code.claude.com/docs/en/llm-gateway-protocol) — variables and headers.
- [Codex configuration](https://learn.chatgpt.com/docs/config-file/config-reference), [advanced](https://learn.chatgpt.com/docs/config-file/config-advanced) — `model_providers`, only `responses`.
- [opencode configuration](https://opencode.ai/docs/config/), [migration](https://opencode.ai/docs/migrate-v1/) — both layouts.
- [Docker credential injection](https://docs.docker.com/sandboxes/credentials/injection/), [nono](https://nono.sh/docs/cli/features/credential-injection), [LiteLLM virtual keys](https://docs.litellm.ai/docs/proxy/virtual_keys) — prior art. The first two were read in full, the third as a search extract.
- [OWASP SSRF](https://cheatsheetseries.owasp.org/cheatsheets/Server_Side_Request_Forgery_Prevention_Cheat_Sheet.html).
- crates.io pages of `hyper` and `reqwest` — age, versions, downloads.
- Local probe: Claude Code 2.1.358, `auth status` under a throwaway `HOME` with a dummy key in the user settings: signed in without the flag, not signed in with `--setting-sources ""`.
- [RFC 6761](https://www.rfc-editor.org/rfc/rfc6761): special-use names, `.invalid`.
- Probes of 2026-12-24, all with dummy values and a throwaway `HOME`: Claude Code 2.1.358 against a local fake server (§7.9, D10); a replaced `fetch` over a Unix socket in Node 24.18 (D2); the sandbox's file rules on stand-in state files (§9). Pi itself was not executed.
