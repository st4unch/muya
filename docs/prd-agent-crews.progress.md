---
status: done
prd: prd-agent-crews.md
---
# Progress

2026-12-24: design decided by the agent, as asked. Branch `feat/agent-crews` from 5.0.26. Finished the same day, not released.

## Decisions

| Decision | Why |
|---|---|
| A program in muyad leads a run, not a model | It cannot forget a rule, cannot loop, and costs no tokens |
| Only Muya writes the todo; members answer with a JSON block | Two agents can never overwrite each other's marks |
| "Done" needs evidence for each condition, and a separate agent checks | Agents tend to declare success early |
| 3 tries per item and 60 turns per run, then it stops and asks | No endless loop |
| Items that share paths, or name none, run one after another, across all runs | No collisions. It is not enforced on the files themselves |
| A used-up plan is waited out and costs no try | Unattended work goes on by itself |
| Background agents cannot start crews | No crews that start crews |

## Evidence

| AC | Result |
|---|---|
| AC1-AC5 | `muya-core --test crews` 22/22 (40/40 after the PRD review below), with a scripted stand-in for Claude |
| AC6 | `muyad --test background`: the MCP tools from a Claude, a Codex and an OpenCode tab, with processes of those names; since 2026-12-24 also the real Codex 0.179 and OpenCode 2.5.1 on their own screens (`live_the_real_codex_...`, `live_the_real_opencode_runs_a_crew`) |
| AC7 | `verify-background-agents.sh` 91 checks, 0 failures; screenshots looked at in dark and light. Swift 586/586 |
| AC8 | Real Claude, 57 s: wrote a four-member hospital crew from one Turkish sentence, and the Developer crew repaired a small Python project. No check failed in that run, so a second one (30 s) planted a mistake: the real checker sent it back, the same agent repaired it, the second check passed |

Found in review and fixed: an old answer counted again when a later turn was cut off; a check's own conditions read like work to do; a check that found
something was refused for missing evidence. Two broker tests failed now and then, in 5.0.26 too: tests sharing one identity did not take turns. 25/25 after the fix.

## Review of the whole diff (2026-12-24, by the author; no second reviewer)

Each was fixed; all but the clock ones were first shown by a failing test:
- Two checks at once: what one sent back could be repaired while the other still looked at it, and the old "passed" stayed valid.
- Running only some steps lost the order when a step between them was left out.
- Text sent to a run that had asked nothing was dropped. It is now added to the goal.
- A run that ended at "needs you" could leave an idle agent open, taking one of the places.
- Waiting for a free place wrote the file and woke the app twice a second.
- Stopping a run cost its current item a try.
- Time asleep counted as working time, and an old plan limit could shorten a later wait (no test of the whole path).

Known and left: a check can run while another run changes the same folder, and then judge half-finished work.

## Review against the PRD (2026-12-24, three reviewers besides the author: PRD and code, assumptions, code)

Every finding was checked in the code by the author. 15 tests failed first for the reasons expected, then passed.

| Found | Now |
|---|---|
| A check without items to send back could say FAIL and the run still ended as "Done" | A check answers `passed`. Not passed ends at "needs you" with the reason |
| What the goal needs and no item covers had nowhere to go | It goes to the item closest to it, and that one is opened again |
| A check could pass without any evidence | Refused |
| A checker could repair the work and approve its own repair | If a file it judges changed, came or went meanwhile (with or without git; not what git ignores), the check does not count and a new checker looks. What changes at every check (a build product) is accepted and named in the note |
| Any agent could silently replace a crew of the user, or of another session | Only the session that wrote it, or the operator. "New crew" never replaces one either. The row says who wrote a crew and which tools it can use |
| An agent could restart a stuck run without end | Three times, then only the operator |
| An agent stopped by hand started again at once | The item asks how to go on |
| About 30 long items made the check too long to start | All parts share a fixed length |
| A check could judge files while another run changed them ("known and left" before) | They take turns, across runs |
| Files were given away while the old agent was still closing | Only when it is gone |
| An unanswered question could be deleted by later runs | Only finished and stopped runs make room |
| An answer of more than 64 KB lost its end, the part that counts; a code fence inside the text broke it | The end is kept; only a fence at the start of a line counts |
| A run at the end of its turns, or waiting for a place, did not say why | It says which items are open and the last reason, or that all places are taken |
| An answer typed on the page went to another item if that one asked meanwhile | It stays with its question |
| The Mac could go to sleep over a run | `caffeinate -i` while a run works, not while it waits for a plan |

Only the live runs showed these two: a Pi checker sent right work back three times over a condition nobody could prove any more ("numbers.txt is
unchanged"), and a member asked instead of repairing when its item contradicted the goal. The checker now sees the evidence given, plans avoid such
conditions, and the goal counts above the item.

### Acceptance, compared with the code

| AC | State | Evidence |
|---|---|---|
| AC1 | met | `crews.rs` `a_definition_that_cannot_work_is_refused_with_the_reason` |
| AC2 | met | `a_plan_adds_items_and_only_free_ones_run_together`, `items_on_the_same_files_take_turns_even_across_runs`, `a_run_keeps_to_its_own_number_at_once` |
| AC3 | met | `a_failed_check_sends_the_item_back_and_looks_again`, `a_check_that_never_passes_ends_at_the_last_try`; live `live_a_real_check_sends_work_back` 2/2 |
| AC4 | met | `an_answer_without_evidence_is_not_done`, `a_question_waits_for_its_answer_while_the_rest_goes_on` |
| AC5 | met | `a_used_up_plan_is_waited_out_and_costs_no_try`, `a_plan_that_stays_used_up_ends_the_wait`, `a_run_goes_on_after_a_restart`, `all_turns_together_have_an_end` |
| AC6 | met, also with the real Codex and OpenCode | `background.rs` `a_crew_is_saved_run_and_read_over_mcp` (now also answer and stop), `codex_and_opencode_tabs_...`; a background agent is refused for all six calls |
| AC7 | met | `verify-background-agents.sh` 99 checks, 0 failures, now with Change, Delete, Stop and a part of a crew; dark and light looked at |
| AC8 | met | live: hospital crew written and a small Python project with two mistakes repaired |

Live besides that: Daily jobs with real Claude, and a plan, work and check crew on Pi with a real model (3/3 after the repair).

### Where the code differs from the PRD (the PRD is left as it was)

- Rule 8 says a cut-off item gets a new agent. It gets the same one back, with its memory, and is told what happened.
- Rule 10: "without asking" means that Claude's own permission questions are off for members that change or check files. That is also so for other background agents. Readers are held to reading.
- `only` promises no more than the chosen steps. Without a check step nothing is checked.
- Not in the PRD: tries 1-5, parallel 1-5, turns 1-200, minutes 1-240; 12 members, 30 steps, 60 items; 10 runs at once, 30 kept, 100 crews; goal up to 32 KB.

### Found by running the real programs (2026-12-24)

| Found | Fixed |
|---|---|
| Newer Codex starts its MCP servers in a shared background server, outside the Muya tab. Muya then cannot tell the tab and refuses crews, messages and the vault | Muya starts, resumes, forks and restores Codex with `--no-daemon` when the installed Codex lists it (`agents.codex_no_daemon`) |
| Resume of a past Codex or OpenCode conversation on the Sessions page typed the bare command: no permission mode, whichever program is first on PATH, and outside the tab | It uses the same command builder as everything else |
| The look at a check's files read large files whole, could hang on a link to a pipe, and would have gone through the home folder | Files from 4 MB by size and time, links not followed, the home folder itself not looked through |
| "The check before changed X" blamed the check for what others wrote | It says that X changed while the check was at work |

Limits: `codex agents` (the manager) needs the shared server, so conversations started from it stay unknown to Muya.
A Codex tab opened before the update has to be reopened. "Copy resume command" stays the bare command. `codex exec` and `opencode run` are not agent tabs.
In the home folder itself, and in a folder without git and with more than 50,000 files, a check that changes files is not noticed.

## Not tried

- The Video crew with a real model (it needs an image tool); the hospital crew was written but not run.
- A run across a real plan limit (tested with a stand-in only).
