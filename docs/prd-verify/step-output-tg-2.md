
## Retry 0

Phase tg-2: AC-10, AC-11, AC-18 done.
- `Dialogs.group(...)` sheet (420 pt, list max 320 pt, scroll beyond), "Group…" wired via `openGroupSheet(for:)`, `tgroup-sheet` hooks.
- `bash app/build.sh test`: 486 tests, 0 failures. `bash app/verify-groups.sh` (after `bash app/build.sh`): 0 failures, all Phase 1 and Phase 2 steps PASS.
- Not covered: scroll=1 with >8 terminals and light/dark screenshots (not asserted); AC-19 split row is Phase 3 (code path exists).
- Deviation: commit trailer uses "Claude Sonnet 5.5" (actual model), not "Opus 5.5".
