# PRD: search in session histories (Muya 5)

Status: approved for implementation by the review in the progress file. Base: `feat/update-all`. Replaces the search part of `prd-session-search-export.md`.

## 1. Intent (operator, 2026-12-25)

"Improve the search of the Sessions area, above all for the histories of agent sessions, and add it to the MCP too."
Actor: the operator on the Sessions page, and an agent through Muya's MCP server. Success: a conversation from any of the three agents is found by
what was said in it, the best one is on top, and one step leads to the place. Failure: a session is there but not found, or the words are found and not shown.

## 2. What is wrong today

| Today | Effect |
|---|---|
| `sessions.search` reads only `~/.claude/projects` (`sessions.rs`, `all_transcript_refs`) | words in Codex and OpenCode conversations are never found |
| The whole input is one phrase | "vault timeout" misses "timeout of the vault" |
| Only upper and lower case are equal | "calisti" misses "çalıştı"; "I", "ı", "İ" and "i" differ |
| Hits come newest first, one snippet from the first hit | a passing mention in tool output hides the real conversation |
| The preview loads the last messages of the file | an older hit is not in it |
| No tool for agents: `read_session` knows only running sessions | an agent cannot ask "where did we decide this?" |

## 3. Not in this work

Search by meaning (embeddings), archived sessions, files on another Mac, an index on disk, changing or deleting histories.

## 4. Behaviour

1. Words are separated by spaces and all must occur, in any order and any message. `"in quotes"` is one phrase. A word may also be met by the session's name or folder.
2. Equal: upper and lower case, letters with and without accents, and i, ı, I, İ.
3. Each result has up to three passages: who said it (you, the agent, a tool), when, and the text around the words. Conversation is preferred to tool output.
4. Order: all words in one message, then the phrase in order, the name, the number of hits, and how recent it is.
5. The page shows two passages per card with the words marked and the number of hits. While a search is active the flat list is in this order; grouping by project stays as chosen.
6. The preview opens at the best passage, with the messages around it, and steps through the hits. It works for OpenCode too.
7. MCP: `search_history {query, agent?, folder?, all_folders?, days?, tool_output?, limit?}` returns the same results without the caller's own session. `read_history {session, message?, folder?, all_folders?, tool_output?, limit?}` reads around a passage.
   Since 5.0.29 an agent gets by default only its own folder and no tool output; values of the Password Store are masked before anything is matched, counted or cut (`masking: "patterns"` while it is locked or absent; while it is locked, `all_folders`, another folder and `tool_output` are refused with `VAULT_LOCKED`). What was masked reads `[masked]`, without the name of the entry;
   one search at a time, at most 10 s, then `complete: false` with the newest first; `unreadable` names what could not be read; `notes` says what was left out.

## 5. How it fits in

- New module `muya-core/src/history_search.rs`; `sessions.search` in `rpc.rs` calls it. Superseding a search stays a matter of the app: an agent's search never ends the operator's.
- Files are opened only after `history::checked_transcript_path` (Claude) or below `codex::sessions_root` (Codex). OpenCode's database is read by the system's
  `/usr/bin/sqlite3`, read-only, without the user's `.sqliterc`; first `session_message`, then the older `message` and `part`.
- MCP answers go through `redact_resp` like `read_session`. Both tools are read-only, group `sessions`.
- App: `SessionsPage`, `SessionCards`, `TranscriptPanel`, `PageLogic`. English texts, existing kit.
- Kept as they are: the filters `session= include= path= id= branch=`, the filter bar, pins, resume, export, clean-up.

## 6. Contract

`sessions.search {query, sessions:[{id, cwd, path?, name?, agent?}], all, filter?: {agent?, folder?, name?, id?, since?, keep?}, report?}` -> with `report` `{matches, total, complete, unreadable, late}`, else `[{sessionId, agent, path?, snippet, matchCount, score, passages:[{message, role: "user|assistant|tool|session", at?, snippet}]}]`.
`sessions.around {id, agent, path?, message?, limit}` -> `{messages:[{message, role, at?, text}], earlier, later}`. No `message`: the end. App only.
`message` is the line in a transcript or the sequence number in OpenCode. Both only grow, so a passage stays valid while the conversation goes on.

## 7. Decisions

| Question | Choice | Why not the others |
|---|---|---|
| Index or reading | read the files each time, results cached per file until it changes | An index on disk is a second copy of private conversations to protect, update and delete. Measured in the progress file; if reading gets too slow an index can sit behind the same contract |
| SQLite | the system's program | A linked library is a new dependency for one query |
| `read_session` or new tools | two new ones, both about what is stored | `read_session` is about a running session and its state, addressed by name; a past one has only an id |

## 8. Lasting

Formats belong to the three CLIs. Unknown lines are skipped, a missing table gives no rows and never an error for the other agents. No stored data, no keys, no migration.

## 9. Assumptions and risks

| Assumption | If wrong |
|---|---|
| Passages may hold secrets a person typed. Agents on this Mac can read these files already | redaction masks the Password Store's; the tool can be switched off like every other |
| Histories stay below a few GB | search gets slow, not wrong; see §7 |

## 10. Acceptance

1. One word that is only in a Codex, only in an OpenCode (both table forms) and only in a Claude conversation finds exactly that session.
2. Two words in different messages find the session; with quotes they do not.
3. `calisti` finds `ÇALIŞTI` and `çalıştı`; `istanbul` finds `İSTANBUL` and `ISTANBUL`.
4. A session with both words in one message is above one with them apart, and that is above one with tool output only.
5. A word in the folder and a word in the text find the session.
6. A path outside the allowed folders is never opened; a broken database, no database and a cut line give no error.
7. On 600 synthetic transcripts of 1 GB in total the first search takes at most 2 s and a repeated one at most 0.1 s (release build).
8. An agent's search does not stop the app's search.
9. `search_history` obeys `agent`, `folder`, `days` and `limit`; `read_history` with a session and message from it returns that message.
10. Real app, dark and light: two marked passages on the card, the best on top, the preview at the passage, next and previous hit, an OpenCode preview.
