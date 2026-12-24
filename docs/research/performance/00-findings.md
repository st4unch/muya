# Muya 5 — performance research (2026-12-16)

Read-only research. No code changed. Goal: improvements that do not change behavior.

## Live measurement (60 s, idle)

| Process | Avg CPU | Max CPU | RSS |
|---|---|---|---|
| muyad (broker + scheduler) | 1.08% | 2.0% | 27 MB |
| app `muya` | 0.67% | 2.0% | 119 MB (top: 631 MB, likely shared WebKit memory) |
| muya-ssh-mcp ×8 | 0% | 0% | 1–2 MB each |

- Idle is already light. Nothing above 3% CPU, so no stack sample was taken.
- Caveats:
  - The app showing WebKit memory may be classic Muya 4, not Muya 5.
  - No `muya-ptyd` process was found.
  - Wakeups were not captured.
  - Redo the measurement with `native/app/measure-ac24.py`, which has an occlusion + idle CPU scenario, on a dev stack.
- 8 `muya-ssh-mcp` sidecars, some 3–9 days old, look like leftovers of closed sessions. That is a possible cleanup leak.

## Ranked list (gain / risk)

| # | Where | What | Gain | Risk | Fix |
|---|---|---|---|---|---|
| 1 | `native/Cargo.toml:13-15` | Release profile has only `strip` | med | low (build only) | `lto = "thin"`, `codegen-units = 1`; keep panic=unwind |
| 2 | `App/FrameWiring.swift:10,327` | 2 s `statusTimer` → daemon IPC even when window is hidden | med | low | `guard windowVisible` in `pollStatus`; poll once on show |
| 3 | `App/SessionsPage.swift:169` | 10 s `reloadAgents` spawns `claude` (~0.2 s CPU) even when occluded | med | low | skip tick when `!windowVisible` |
| 4 | `App/UI.swift:365` | 3 s `refreshDirectories` (proc_pidinfo per session, main thread) never stops | low-med | low | stop/start in `setWindowVisible`, like `frameStats` at `UI.swift:635` |
| 5 | `muya-core agents.rs:126` etc. | `claude_bin()` + `--json` probe may run uncached per call | med (if uncached) | low | cache in `OnceLock`; verify callers first |
| 6 | `Inspector/InspectorPane.swift:549` | 5 s reload = git status + diff + 3 MB transcript tail, even when nothing changed | med | med | skip when `.git/index`, HEAD and transcript mtime/size unchanged |
| 7 | `App/FileTree.swift:59-70` | `git check-ignore` blocks main thread up to 2 s | med (hitch in big repos) | med | background queue + generation token (pattern: `InspectorPane.swift:633`) |
| 8 | `muya-ptyd/src/lib.rs:474`, proto `output_frames` | 2 copies per output chunk; 1 MiB copy on attach | low-med | low | single-allocation `encode_output(&[u8])` |
| 9 | `muya-ptyd/src/lib.rs:466-481` | Session lock held during blocking socket write → slow client stalls PTY | high under backpressure | med (ordering guarantee at `lib.rs:392`) | investigate first; write after releasing lock, same thread |
| 10 | `FileTree.swift`, `SessionsPage.swift:239`, `InspectorPane.swift:701` | full `reloadData()` every apply | low-med | low | skip when the new model equals the old |
| 11 | `muyad/src/rpc_git.rs:67-82` | `try_wait` + 5 ms sleep loop | low | low | back off 1→20 ms |

Leave as is:
- Paste→Enter sleeps (`terminals.rs:92`, `lib.rs:700`) protect agent input timing.
- PTY read coalescing changes frame boundaries.
- The 60 s / 6 h background threads are fine.
- `SchedulesPage` 3 s poll is already gated.

## Plan

- **Step A — no behavior risk:**
  - Items 1–4 and 10.
  - Proof: `measure-ac24.py` before/after (idle CPU, wakeups while hidden). Run `verify-p*.sh`, `verify-inspector.sh` and `verify-files.sh` to show nothing breaks.
- **Step B:**
  - Items 5, 8 and 11.
  - `cargo test --workspace` + `verify-terminal.sh`.
- **Step C — needs measurement first:**
  - Items 6, 7 and 9.
  - Each gets its own verify run. Item 9 needs a slow-client test written first.
- **Separate:** find why `muya-ssh-mcp` sidecars outlive their sessions.

Sources:
- Swift audit: `native/app/Sources`.
- Rust audit: `native/crates`.
- Live measurement: `top`/`ps` on the running stack (raw samples were in the session scratchpad).

## Results

- **Sidecars:** the 8 `muya-ssh-mcp` processes are not a leak. Each has a live `claude` or Codex parent session, and each exits on stdin EOF (`src-tauri/src/bin/muya_ssh_mcp.rs:2240-2243`). Nothing to fix.
- **Step A** (branch `perf/step-a`) covers items 1–4.
  - `measure-ac24.py` before and after:

    | | Before | After |
    |---|---|---|
    | Visible, 25 sessions | 12.9% | 12.8% |
    | Minimized | 0.0% | 0.0% |
    | Restore stream | 57.1 ms | 57.9 ms |

    The hidden case was already at the floor, so the gain is fewer wakeups, IPC calls and `claude` spawns while hidden. It does not show in CPU%.
  - Checks:
    - `app/build.sh test`: 506/506.
    - `cargo test --workspace`: 1178/0. Run it with `CARGO_HOME` exported. Without it, the 60 nested-build tests fail under a throwaway HOME.
    - `verify-p0`, `verify-rail`, `verify-inspector`, `verify-pages`: PASS.
    - `verify-p3` was not run, because it needs the dev app frontmost and its key events can reach the host Muya.

## Independent review (Codex, 2026-12-16): SHIP-WITH-FIXES

| # | Finding | Assessment |
|---|---|---|
| 1 | `windowVisible` starts `true`, so a hidden-start switch-takeover replica keeps its timers until the first occlusion event (`UI.swift:347,378`). | Pre-existing; the same applied to drawing and frameStats before this change. Not fixed: touching startup visibility risks the seamless switch handoff for a gain limited to the takeover window. |
| 2 | The 3 s directory timer also drives `followClaudeTitles()`, so a `/rename` done while the window is hidden appears when it is shown again. | Accepted. `setWindowVisible(true)` calls `refreshDirectories()` immediately, so no rename is lost. |
| 3 | The gain was not quantified. | Now measured, release build, LTO off with 16 codegen units vs thin LTO with 1 codegen unit (table below). Runtime CPU gain is not measurable at idle; the gain while hidden is fewer IPC calls and `claude` spawns, not CPU%. |

Release build, before vs after:

| | Before | After |
|---|---|---|
| `muyad` size | 34.7 MB | 26.0 MB (−25%) |
| `muya-ptyd` size | 1.38 MB | 1.23 MB (−11%) |
| Clean build time | 60 s | 96 s |
