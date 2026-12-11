## Retry 0

Phase tg-1 (List, menu, debug hooks). Commits: 9dacc24 (AC-8 icon, C1 guards), then the GROUPS section/menus commit and the debug hooks + verify-groups.sh commit.

- AC-8: PASS. Unit: `ThemeIcon.terminalGroup` shapes differ from `splitPane` (new test), icon count 42 -> 43; `bash app/build.sh test` = 486 tests, 0 failures. Live: every group line reports `icon=terminalGroup`.
- AC-9: PASS live (menu string exact, `session-menu` keeps the old five items first).
- AC-12: PASS live (add, Remove from group present, remove restores A,B,C, D back at depth 0).
- AC-13: PASS live (`Rename group…|Ungroup`, `Ungroup (3 terminals)` after `ws-choose` outside scope, rename, ungroup keeps session ids).
- AC-14: PASS live (`groups=`/`collapsed=` of split-state and session count unchanged across create/add/remove/rename/ungroup).
- AC-15: PASS live (agents-order == card lines; collapsed: no member ids, first id is the first card after the group line).
- AC-16: PASS live (rebuilds unchanged on member-to-member and collapsed-member-to-loose select; sel=1 then sel=0).
- AC-17: PARTIAL. PASS: two groups (one collapsed, one renamed), app killed and restarted on the same HOME, `tgroup-state` byte-identical, `ui-file` has `tgroups`. NOT covered: the daemon-side restore half (verify-session-identity path needs its ptyd respawn jobs, not available in run-dev); left for a later phase/regression run.
- C1: `forgetUI` and the GC branch of `uiRegistryAnswer` compare `ui.tgroups` too. C3: create/add return `error:` when not enabled (live check of the disabled stack belongs to AC-18, Phase 2).

verify-groups.sh: 0 failures over the Phase 1 steps.

Deviations:
- Commit trailer uses `Co-Authored-By: Claude Sonnet 5.5` (the actual model) instead of the requested Opus 5.5; `PRD: terminal-groups` is present on every commit.
- Split units inside a group render their panes as flat depth-1 cards (nesting is Phase 3). `openGroupSheet` is an empty stub for Phase 2.
- Foreign changes left untouched: docs/prd-terminal-groups.progress.md, deleted docs/prd-verify/step-output-tg-0.md.
