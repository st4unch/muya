<!-- Created by Claude — Classification: INTERNAL -->
# Mini-PRD: Background agents tell their owner when they stop

- Date: 2026-12-24
- Type: mini-PRD
- Scope gate: mini-PRD applies — no new technology, table, dependency or access rule. `jev-prd-check.py size`: mini-prd (p=0.80).
- Base: 5.0.27 (`081c730`)
- Review: pending

## 0. Intent Lock (the only operator input — closed)

Locked: `2026-12-24` · Approved by: the operator

| Field | Locked value |
|---|---|
| Actor — who triggers it | An agent in a Muya tab (Claude, Codex or opencode) that starts a background agent or a crew run. The operator, 2026-12-24: the message must reach the session that opened the agent; this is very important. The operator needs only the state, not the result |
| Success — observable, binary | When that agent finishes its turn, fails, or waits for the operator, one short line is submitted in the session that opened it, and in no other. If it cannot be typed at that moment it waits; it is not lost |
| Failure — observable, binary | The line goes to another session or is lost without a trace; it answers a permission question, mixes with text the operator is typing, runs as a command in a shell, or carries text written by the background agent |
| Explicit out-of-scope | The reply itself in the message; notices to other tabs, other Macs or closed sessions; agents that the operator started in the app |
| User-facing naming | Argument `notify` (default `true`; `false` turns it off); line: `[Muya] Background agent "<name>" finished. Read the result with read_background_agents.` |

Anything not covered here and needed later → §8. No question goes back to the operator.

## 1. Problem
Muya 5.0.27 tells a session that its background agent or crew is over, but only a Claude session that Muya started with its channel flag
(`background::tell`, native/crates/muya-core/src/background/mod.rs:21). The result of `push_channel` is ignored there: for Codex, for opencode
and for a Claude without the flag the message is lost without a trace, and an agent that waits for the operator tells nobody. Seen on
2026-12-24 with an opencode owner: its agent was done, and it heard nothing.

## 2. Scope
- In: one delivery behind `background::tell` for agents and crew runs: channel first, else a line typed into the owner's tab; holding it back; `waiting` as a third reason; the argument `notify` on `start_background_agent`; tool text and skill text.
- Out: everything in the Intent Lock's out-of-scope row; any new surface in the app.

## 3. Acceptance Criteria (binary)
- [ ] AC-1: Without any argument, an owner tab that is free gets exactly one submitted line within 3 s after the agent's state becomes `idle`, `failed` or `waiting`. The texts are `finished`, `failed` and `needs the operator`.
- [ ] AC-2: With `notify: false` nothing is typed in any tab. No notice ever goes to a tab other than that of the session that started the agent, also when several tabs have the same name, folder or program.
- [ ] AC-3: The line holds only fixed text and the agent's name. In the name every character except ASCII letters, digits, space, `.`, `_` and `-` is replaced by `_`, and it is cut at 64 characters. A reply, an error or a task text of the agent never appears in it.
- [ ] AC-4: While the owner's tab shows a permission prompt or another question, nothing is typed. When the prompt is gone the line comes once, within 3 s.
- [ ] AC-5: While the operator has unsent input in that tab, nothing is typed. Unsent input: a printable key or a paste arrived from an app after the last Enter, Ctrl-C or Ctrl-U in that tab. In addition 2 s must have passed since the last key of the operator.
- [ ] AC-6: The line is typed only if, right before typing, the tab still runs the same agent program in the same owner session. If the program ended and a shell is there, nothing is typed; the notice waits and comes when the same session runs in a tab again (for example after a resume).
- [ ] AC-7: If the owner has read the ended state with `read_background_agents` (also through `waitSeconds`), sent the agent a new message, or stopped it before the line was typed, the notice is dropped.
- [ ] AC-8: Several agents of one owner that end while the line is held back give one line that names at most 5 of them and the number of the others.
- [ ] AC-9: A second turn after `send_to_background_agent` gives a new notice when it ends. A state that is reported twice gives one.
- [ ] AC-10: A held notice has no time limit. It survives a restart of `muyad` (the record keeps that a notice is due, without any text) and comes within 5 s after the restart if the tab is free. It ends only through AC-7 or when the agent's record is removed.
- [ ] AC-11: A background agent cannot get or cause a notice for another tab: the target is only the verified owner of the record. `notify` changes no right of any caller. An agent handed on through `send_to_background_agent` keeps its owner.
- [ ] AC-12: The answer of `start_background_agent` says whether a notice will come (`notify: true|false`). If the owner cannot be typed to, it is `false` with a reason, and the agent starts all the same.
- [ ] AC-13: Claude (without a channel), Codex and opencode owners each pass AC-1 and AC-4 in a test through a real `muyad` with a stand-in program in a real terminal.
- [ ] AC-15: A Claude owner with a live channel gets the notice through the channel as in 5.0.27, and nothing is typed. If the channel is gone when the notice is sent, the notice is typed under the same rules. It never comes both ways.
- [ ] AC-16: The end of a crew run, or a question of one, that 5.0.27 announces with `tell`, reaches Codex and opencode owners in the same way. Members of a crew give no notice of their own, as in 5.0.27.
- [ ] AC-17: Nothing is typed while the tab's agent is being restarted by the session refresh of 5.0.27; the notice comes after it.
- [ ] AC-14: `start_background_agent`, `read_background_agents` and the skill text name `notify` and `waitSeconds`, and say not to poll.

## 4. Protection List (do not touch)
- `send_to_session`, `send_terminal`, `broadcast` and `compact_session`: arguments, texts, idempotency.
- Who may use the background agent and crew tools, and the owner stored in a record.
- The rules of 5.0.27 for when there is no message: the owner waits for the end right now (`awaited`), the turn was stopped (`halted`), the agent is a crew member (`seat`).
- The bytes that the operator types: they are looked at in passing, never changed, delayed, stored or logged.
- The first 45 tools of the catalog golden file, byte for byte.
- `background-agents.json`, except for two optional fields per record (`notify`, `noticeDue`) with defaults, so that an older version still reads it.

## 5. Integration / Harmony (do not leave blank)
- Auth: the owner is the verified session of the caller, found through the process ancestry of the peer, native/crates/muya-core/src/broker.rs:477; a background agent has no right to start one, native/crates/muya-core/src/background/manager.rs:693.
- Service/Table: the end is found in the manager and handed to `tell`, native/crates/muya-core/src/background/manager.rs:299; crews do the same, native/crates/muya-core/src/background/crew_run.rs:554. The record is native/crates/muya-core/src/background/manager.rs:43.
- Convention: channel first, then the terminal, as `deliver_chat` does for chat messages, native/crates/muya-core/src/broker.rs:3497. Tab kind, session and open prompt come from `Muyad::terminals`, native/crates/muyad/src/terminals.rs:19; typing with a pause before Enter from `type_text`, native/crates/muyad/src/terminals.rs:85; a tab in a refresh is refused by `not_refreshing`, native/crates/muyad/src/refresh.rs:103.
- Operator's input: keys of the app arrive as `Frame::Input` at native/crates/muyad/src/lib.rs:1042; what Muya types itself goes through `send_input` directly, native/crates/muyad/src/lib.rs:622, so the two can be told apart.
- Risk of breakage: typing at the wrong moment. Prevented by AC-4 to AC-6 and AC-17, checked again right before typing, under one lock per tab so that two notices cannot mix.

## 6. Decisions (with agent attribution)

| # | Decision | Why | Decided by |
|---|---|---|---|
| D1 | On by default, `notify: false` turns it off | The operator: the session that opened the agent must get the message. An option that agents forget would not give that. An owner that waits with `waitSeconds` has read the result and gets no line (AC-7) | drafter, from the Intent Lock |
| D2 | Fixed text without the reply | A background agent reads untrusted material; its words typed into another agent's prompt would act as instructions | drafter |
| D3 | One worker thread in `muyad` looks at held notices every second, only while there are any | A chain of events for "prompt gone" does not exist for all three programs; an idle daemon does nothing | drafter |
| D4 | Unsent input is derived from the kind of keys, kept as one flag and one time per tab | The screen of three programs cannot be read reliably for a draft; the bytes themselves are never kept | drafter |
| D7 | The channel stays the first way for Claude | It needs no typing and cannot meet a prompt or a draft; 5.0.27 ships it | drafter |
| D5 | Rejected: an event only to the app | The owner is an agent, not the operator, and the app may be closed | drafter |
| D6 | Rejected: a blocking tool call until the end | Exists as `waitSeconds`, limited by the tool time limits of the clients | drafter |

## 7. 10-Year Operation (short but not empty)

| Topic | This feature's answer |
|---|---|
| Dependency lifespan / EOL | No new dependency. Prompt detection of the three programs is the existing one; when a program changes its screen, the same place needs the same repair as today |
| Schema / data evolution | Two optional fields in the record. Records of older versions have no `notify`: they get no notice for a turn that ended before the update |
| Key / cert rotation | No new secret |
| Backward compatibility | Callers need no change. New for them: one line in the tab when an agent ends |
| Handover / runbook | `muyad`'s log says for each notice: agent id, tab id, and typed, held (reason) or ended (reason). No text of the operator or an agent |

## 8. Assumption Register

| # | Assumption | Why it's the most defensible choice | What would falsify it | Risk |
|---|---|---|---|---|
| AS1 | A busy program in the owner's tab takes a submitted line as its next message | Claude Code queues it, and `send_to_session` relies on it already | A program that drops it or stops its work: then hold the line until the tab is not busy | The notice is lost; `read_background_agents` still works |
| AS2 | A draft that the operator leaves unsent for hours may hold the notice for hours | Mixing with a draft is the worse error | The operator reports late notices | Late notice; it comes after the next Enter, Ctrl-C or Ctrl-U |
| AS3 | The time between the last check and the typed Enter (about 0.2 s) can still see a new prompt | It cannot be closed from outside the program; the text comes first as a paste, and Enter is not sent if a prompt appeared after the paste | A prompt answered by a notice | One wrong answer to a prompt; the text itself holds no key such as a lone `y` or `1` |

| AS4 | After `/clear` a Claude tab holds another session, which gets no notice for agents of the old one | The new session has no right to read those agents either, and does not know the task | Operators expect it in the same tab | The agent's end shows on the Agents page only |

## 9. Open Questions
1. Does Codex take a submitted line while it works? — Owner: `prd-run-impl` — Status: open; default: hold the line until its turn is over.
