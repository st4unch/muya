## Retry 0

MODEL: claude-sonnet-5-5

Status: all ACs implemented and verified live.

- Carried defect: AgentsPanel renders units inside a group (split header depth 1, panes depth 2, loose cards depth 1); a split whose keys are in a terminal group is excluded from SPLITS. verify-groups: agents-order each id once, no SPLITS section, split line once.
- Carried AC-17 restore half: `verify-groups.sh restore` (also run at the end of the default run) uses the verify-update-keeps-sessions stack, kill -9 ptyd, waits for the restore; both members' uuids still in `tgroups` keys of ui-file, tgroup-state lists the sessions with those uuids.
- AC-19..AC-24: verify-groups.sh steps added; `tgroup-filter N` hook (agents-filter restores the tab, so it cannot test the Waiting tab); sheet name field label "Group name" (also on the cell) and checkbox labels "Add NAME to the group" (ax-tree sheet open was unlabelled=1 before).
- AC-25: build.sh test 486 tests 0 failures; verify-split-groups, verify-split, verify-switch-guard rc=0; the three git-log checks print nothing outside §5/docs.
- verify-groups.sh: 127 PASS, 0 failures (main stack 0, restore stack 0).
- Docs: docs/SYSTEM.md 15.4 session-ui.json row; CHANGELOG [Unreleased] entry.
