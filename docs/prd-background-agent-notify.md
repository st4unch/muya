# Mini-PRD: Background agents tell their owner when they stop

- Date: 2026-12-24
- Type: mini-PRD
- Scope gate: mini-PRD applies — no new technology, table or dependency, and no right of any caller changes. `jev-prd-check.py size`: mini-prd (p=0.80).
- Base: 5.0.27 (`081c730`)
- Review: APPROVE, 90/100, 0 P0 — 3 rounds · `fable` subagents · session model: Opus 5.6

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
- In: one delivery behind `background::tell` for agents and crew runs, with three ways (D1); the reasons `waiting` and `interrupted`; the argument `notify` on `start_background_agent`; a ready-state reader per program; tool text and skill text.
- Out: everything in the Intent Lock's out-of-scope row; any new page or view in the app.

Terms used below
- **Owner tab:** the tab of the session that started the agent or run. Stored at the start: the tab's uuid, the program (Claude, Codex, opencode), the pid and start time of the agent program itself (as pinned in native/crates/muya-core/src/broker.rs:1616), never of the tab's shell, and the program's conversation id if Muya knows it.
- **Same owner:** the tab uuid is equal, and either the process is the same one or the known conversation id is equal. If both conversation ids are known and differ, it is not the same owner. A tab number is never enough. For Claude the conversation id is the session id.
- **Ready:** the program's input box is positively seen and empty, no dialog is seen, the program is not busy, and the key flag of AC-5 is clear. What cannot be recognised is not ready.

## 3. Acceptance Criteria (binary)
- [ ] AC-1: The owner gets one notice when its agent becomes `idle` (`finished`), `failed`, or `waiting` (`needs the operator`), and when a restart of `muyad` closed it in the middle (`was interrupted by a restart of Muya`). In a ready tab the line is submitted within 3 s.
- [ ] AC-2: With `notify: false` there is no notice. No notice ever reaches a session that is not the same owner, also when tabs share name, folder, program or number, after a cold start of `muya-ptyd`, and after a new conversation with a known id was started in the tab.
- [ ] AC-3: The notice holds only fixed text, the id, and the cleaned name: every character except letters and digits of any script, space, `.`, `_` and `-` becomes `_`; control, bidi and invisible characters never pass; at most 64 characters. A reply, an error or a task text of the agent never appears in it. The channel text of 5.0.27 follows the same rule.
- [ ] AC-4: Nothing is typed unless the tab is ready. Tests use recorded or rebuilt screens of each program for: the empty box, the empty box with a placeholder or suggestion, a draft in the box, a busy turn, a permission question, a plan approval, a question dialog, a picker or menu, a pager or editor on top. Only the first two are ready. If a placeholder cannot be told from text by its characters, the reader uses the attributes of the cells.
- [ ] AC-5: The key flag of a tab is set by any typed text, paste, arrow-up or Tab that comes from an app, and by text that another agent types without Enter. It is cleared by an Enter without modifiers, by Ctrl-C, or when the box is seen empty 2 s after the last key. After a restart of `muyad` it starts as set. In any case 2 s must have passed since the last key of the operator.
- [ ] AC-6: Right before typing, under the lock of the tab, it is checked again that it is the same owner and ready. If the program ended and a shell is there, nothing is typed, and the notice waits for the same owner (for example a resume).
- [ ] AC-7: A due notice ends when the owner got the ended state through `read_background_agents` or `read_crew_run` naming it, sent the agent a new message, or stopped it. During a wait with `waitSeconds` the notice becomes due at the end as well; the broker clears it after the answer was written to the caller. The same for `read_crew_run`.
- [ ] AC-8: Notices of one owner that are due together become one line with at most 5 names and the number of the others. At most one line is typed per owner in 30 s; what comes in between is merged.
- [ ] AC-9: A later turn gives a new notice when it ends. A state reported twice gives one. `waiting` gives at most one notice per turn.
- [ ] AC-10: A due notice has no time limit and survives a restart of `muyad` with its reason. It ends only through delivery, AC-7, or the removal of the record.
- [ ] AC-11: While a notice is due, the broker adds a field `notice` to its reply to a request that carries `notices: 1` (sent by sidecars of this version) and whose verified caller is the same owner by the terms above, not by the caller string alone. The sidecar puts it as the first text part of the `tools/call` result, as its last step after `text_output` and the gateway have finished. Each notice is attached once, when the broker's write succeeded. It ends the notice only through AC-7; if the owner has not read the state within 60 s, the typed line stays due. Left out: requests of `client_hook.rs`, `subscribe`, the app and `muyactl`, and every request of a background agent. A reply without the field is byte for byte as in 5.0.27.
- [ ] AC-12: The answer of `start_background_agent` has `notify: true|false`. It is `false` with a reason if no Muya tab runs the caller; AC-11 then does not apply either. The agent starts all the same. Crew runs always notify; `run_crew` gets no argument.
- [ ] AC-13: AC-1, AC-4 and AC-6 pass for a Claude without a channel, for Codex and for opencode through a real `muyad`, with stand-in programs in real terminals that draw the recorded screens and are recognised as the real ones are (a `claude` that lists its own pid in `claude agents`; executables named `codex` and `opencode`).
- [ ] AC-14: A typed notice counts as delivered when, within 2 s after Enter, the box is seen empty or the program busy. If not, Enter is pressed once more, only if the box still holds exactly this line, compared without line breaks and spaces. If that fails or Enter was not sent, Muya removes its own text only when the box is seen and holds exactly this line: one Backspace per character, then the box must be seen empty. If the box is not seen or holds anything else, no key is sent. Text left there keeps the tab not ready but does not set the key flag. The line is not typed again; the notice stays due for AC-11 and AC-20, and the log says `unconfirmed`. Refused input during a handoff counts as not typed.
- [ ] AC-15: A Claude owner with a live channel gets the notice through the channel, and nothing is typed. If the push is refused, the other ways apply. It never comes twice through the channel or the typed line; a tool answer before it is allowed (AC-11).
- [ ] AC-16: The end and the question of a crew run that 5.0.27 announces reach Codex and opencode owners in the same way. Members of a crew give no notice.
- [ ] AC-17: Nothing is typed while the tab is being restarted by the session refresh, or while input is held for a handoff.
- [ ] AC-18: With a notice held, `muyad` starts no process for it: a test counts 0 starts over 100 screen changes and 3 fallback looks. Two exceptions: right before typing into a Claude tab, one `claude agents` call confirms the session id; and the one notification of AC-20.
- [ ] AC-20: A notice that is due for more than 10 minutes raises one notification to the operator through the existing notifier (native/crates/muyad/src/prompt_watch.rs:27), with the cleaned name of the agent and of the owner tab. It stays due. The 10 minutes count from the stored time, also across a restart of `muyad`; the notification comes once per notice.
- [ ] AC-21 (5.0.32): In a Claude tab, a draft that got no key for 2 minutes does not hold the line. Muya puts it aside with Claude's own Ctrl+S, only when Claude shows no other draft aside, and goes on only when it sees the box empty and "draft stashed" above it. The draft is in the box again after the line, also when the line was not taken. After a key of the operator nothing more is pressed. If the box does not empty, that Claude is not asked again. Not when `keybindings.json` names Ctrl+S or `chat:stash`. Text, pasted text and images come back whole.
- [ ] AC-22 (5.0.32): While a notice waits, the operator's views of the agent or run carry `message`, one fixed sentence with the reason. The same reasons are in `notices.log` in the state folder, with ids and without any name or text.
- [ ] AC-23 (5.0.32): The operator hears again of a notice every 2 hours while it stays due, within the limit of AC-20 per hour.
- [ ] AC-24 (5.0.32): A question of a crew run that its owner heard and nobody answered is due again after an hour, at most 3 times.
- [ ] AC-19: The texts of `start_background_agent`, `read_background_agents` and the skills name `notify`, say that a message comes, and say not to poll.

Exact texts: `[Muya] Background agent "<name>" (<id>) finished. Read it with read_background_agents.` with `failed`, `needs the operator` or `was interrupted by a restart of Muya` in the place of `finished`; `[Muya] Crew run <id> of "<crew>" is done. Read it with read_crew_run.` or `… needs an answer. …`; merged: `[Muya] "<a>", "<b>" and <n> more have stopped or need attention. Read them with read_background_agents or read_crew_run.`

## 4. Protection List (do not touch)
- `send_to_session`, `send_terminal`, `broadcast` and `compact_session`: arguments, texts, idempotency.
- Who may use the background agent and crew tools, and the owner stored in a record.
- The rules of 5.0.27 for when there is no message: the owner waits for the end right now (`awaited`), the turn was stopped (`halted`), the agent is a crew member (`seat`). Exception: AC-7, last sentence.
- The bytes that the operator types: they are looked at in passing, never changed, delayed, stored or logged. The same for the content of the input box.
- The answers of tools: AC-11 adds a part, it changes none.
- The first 45 tools of the catalog golden file, byte for byte.
- `background-agents.json` and `crew-runs.json`, except optional fields with defaults: `notify`, `noticeDue` (the reason, the time it became due, and whether the operator was notified), `ownerTab` (the values under "Owner tab"). An older version still reads both files.
- The session refresh of 5.0.27 and its reader of Claude's input box, which may be shared but not changed in behaviour.

## 5. Integration / Harmony (do not leave blank)
- Auth: the owner is the verified session of the caller, found through the process ancestry of the peer, native/crates/muya-core/src/broker.rs:477; a background agent has no right to start one, native/crates/muya-core/src/background/manager.rs:693.
- Service/Table: the end is found in the manager and handed to `tell`, native/crates/muya-core/src/background/manager.rs:299; crews do the same, native/crates/muya-core/src/background/crew_run.rs:554. The record is native/crates/muya-core/src/background/manager.rs:43.
- Convention: channel first, then the terminal, as `deliver_chat` does for chat messages, native/crates/muya-core/src/broker.rs:3497. Tab kind, session and open prompt come from `Muyad::terminals`, native/crates/muyad/src/terminals.rs:19; typing with a pause before Enter from `type_text`, native/crates/muyad/src/terminals.rs:85; a tab in a refresh is refused by `not_refreshing`, native/crates/muyad/src/refresh.rs:103.
- Operator's input: typed text of the app arrives as `Frame::Input` at native/crates/muyad/src/lib.rs:1041; Enter, Ctrl chords, arrows and pastes arrive as `Control::Key` and `Control::Paste` at native/crates/muyad/src/lib.rs:1120. Both are observed. Mouse messages and what Muya types itself are not input of the operator.
- Ready state: Claude's box is read in native/crates/muyad/src/refresh.rs:74; the screen state per program comes from native/crates/muyad/src/actor.rs:250. Codex has no reader for questions and neither Codex nor opencode one for the box: they are new.
- Seam: `Manager` and `Crews` get a callback `notice(…)` beside `changed`, wired in `muyad`, which holds and types. `background::tell` becomes its first way.
- Risk of breakage: typing at the wrong moment. Prevented by AC-4 to AC-6, AC-14 and AC-17, checked again right before typing, under the lock of the tab, taken by everything in `muyad` that types text and Enter.

## 6. Decisions (with agent attribution)

| # | Decision | Why | Decided by |
|---|---|---|---|
| D1 | Three ways: Claude's channel; a typed line in a ready tab; the next answer of a Muya tool | The channel cannot meet a prompt or a draft. Typing wakes an idle owner. The tool answer reaches a busy one at once and needs no typing | drafter, after both reviews |
| D2 | On by default, `notify: false` turns it off | The operator: the session that opened the agent must get the message | Intent Lock |
| D3 | Fixed text without the reply | A background agent reads untrusted material; its words in another agent's prompt would act as instructions | drafter |
| D4 | Ready must be seen; everything else holds the line | A list of known dialogs is never complete, and a wrong line can answer one | reviewers |
| D5 | The box is read, and keys are only a second sign | Keys alone miss history, restored drafts and an Enter that does not submit | reviewers |
| D6 | Held notices are looked at when the tab's screen or keys change, with a fallback every 30 s, from cached state only | `Muyad::terminals` starts processes on each call | reviewers |
| D7 | Rejected: an event only to the app | The owner is an agent, and the app may be closed | drafter |
| D8 | Rejected: a blocking tool call until the end | Exists as `waitSeconds`; the clients limit the time of a call | drafter |
| D9 | Rejected for now: hooks of Claude and Codex | They run on tool use or at the end of a turn, so they do not wake an idle session; Muya's hook needs the operator's consent. The tool answer gives the same for a busy one | drafter |
| D10 | Rejected for now: app-server of Codex, server of opencode | Muya starts both so that each stays in its own tab (5.0.27), and does not use a shared server even where an older Codex offers no `--no-daemon`: whether it can add to an open conversation is not shown, and Muya would depend on a second protocol per program | drafter |
| D11 (5.0.32) | Claude's own Ctrl+S puts a draft aside | It keeps pasted text and images and brings all back after the next prompt by itself (seen with 2.1.358). Rejected: remove and retype (loses pastes), add the line to the draft (mixes with the operator's words), type anyway (sends the draft). Codex and OpenCode have no such key that was seen to work, so there the line waits and AC-22 and AC-23 apply | main session |
| D12 (5.0.32) | An agent may still give a stuck run new tries 3 times only | It is the one brake on a run that nobody watches; the operator has none and the refusal says so | main session |

## 7. 10-Year Operation (short but not empty)

| Topic | This feature's answer |
|---|---|
| Dependency lifespan / EOL | No new dependency. The three ready-state readers depend on what the programs draw, and will break when they redraw. They then fail to "not ready": no wrong line; a busy owner still hears through its next tool answer, for an idle one the operator is notified after 10 minutes, and the log names the program and `not recognised` |
| Schema / data evolution | Optional fields in two files, ignored by older versions. Records of older versions give no notice |
| Key / cert rotation | No new secret |
| Backward compatibility | Callers need no change. New for them: a line in the tab, or a text part before a tool answer |
| Handover / runbook | `muyad`'s log says for each notice: agent or run id, tab id, way, and delivered, held (reason), unconfirmed or ended (reason). No text of the operator or an agent. New screens of a program are added as test files |

## 8. Assumption Register

| # | Assumption | Why it's the most defensible choice | What would falsify it | Risk |
|---|---|---|---|---|
| AS1 | A channel push that is accepted reaches Claude | 5.0.27 relies on it; there is no acknowledgement | An owner with a live channel that never hears | One lost notice, logged with its way; `read_background_agents` still works |
| AS2 | A draft left for hours may hold the line for hours | Mixing with a draft is the worse error, and AC-11 still delivers | The operator reports late notices | Late notice. Falsified on 2026-12-27: one waited about 12 hours; see AC-21 to AC-24 |
| AS3 | Between the last check and Enter (about 0.2 s) a dialog can still appear | It cannot be closed from outside. The text goes in as a paste, and Enter is sent only if the box is then seen with this line (compared as in AC-14) | A dialog answered by a notice | One wrong answer; the text holds no lone `y` or `1` |
| AS4 | After `/clear` a Claude tab holds another session, which gets no typed line for agents of the old one | It does not know the task. Whether Claude reports a new id after `/clear`, and what the channel and the tool answer then do, is measured by a test for all three ways and written down | Operators expect it | The end shows on the Agents page only |
| AS5 | A resumed Claude keeps its session id | The refresh of 5.0.27 relies on it | A resume with a new id | The notice waits; the Agents page shows the end |
| AS7 | A notice in a tool answer may reach a subagent of the owner, which shares its sidecar | It cannot be told apart; AC-11 keeps the typed line due until the state was read | Owners that miss ends while subagents run | The main conversation learns up to a minute later |
| AS6 | In Codex and opencode a new conversation in the same process, with an id Muya does not know, counts as the same owner | It has the same rights in Muya today, and holding the line for ever would break the locked intent | A program that hides its id for good while users switch often | A line about an agent of the conversation before, in the same tab |

## 9. Open Questions
1. How do the empty box, dialogs and busy turns of the installed Codex and opencode look? — Owner: `prd-run-impl` — Status: open; default: what is not recognised is not ready.
