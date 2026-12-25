---
status: done
prd: docs/prd-pi-own-node.md
started: 2026-12-25
---

## Phase Outputs
- `muya-core/src/background/pi_node.rs` (search, download, checks) and `pi_node_tests.rs`: 18 tests, all passed.
- Negative controls: 34 protections taken out one at a time, 34 of 34 made their test fail, each for the reason it names.
- Real run in a throwaway home without Node.js, through `muyad` and the app: Install loaded Node.js 26.15.1 in 10 s and Pi in 20 s.
  `node --version` said v26.15.1; no `~/.npm`, no partial folder was left.
- The five tests with the real Pi ran on a copy of this Node.js inside Muya's Pi folder, sandbox included. On a very busy Mac one of
  them once ran into its 8 s limit; it passed in the repeats.
- `verify-background-agents.sh` covers the row without Node.js and the one after it disappeared.

## Changes
| Date | File | What changed | AC |
|------|------|--------------|-----|
| 2026-12-25 | `muya-core/src/background/pi_node.rs`, `pi_setup.rs`; `muyad/src/main.rs`; the Pi row; tests | Wider search, Muya's own Node.js, buttons for a missing and an old one | AC-1 to AC-11 |

## Decisions
- `.tar.xz` instead of `.tar.gz`: half the download, and `/usr/bin/tar` reads it. Without `include/`, which is 64 MB.
- Beyond the task: "Install Node.js" and "Update Node.js" for an installed Pi. Without them a renewed pin never reaches a Mac that has Pi.
- Volta's real versions are searched, not its `bin`, whose stand-in depends on the folder it is started in.
- Muya's own copy gets 30 s to answer, not 5: macOS took longer than 5 s for its first look at a fresh copy on a busy Mac.
- Security review, two findings, both repaired. Low: a member below a link of the archive passed Muya's check and was stopped by tar only; with
  the pinned hash nobody could have used it. Medium: the folder of the chosen Node.js was in the PATH of an agent's commands, so `npm install -g` of an
  agent without the sandbox would have written into the Node.js that Pi runs on. Muya's own copy is no longer in that PATH.

## Open
- Muya has no way to remove Pi. Its Node.js lies in the same folder and goes with it when there is one.
- No second reader has reviewed the PRD.
- A SOCKS proxy: npm can use it, this download cannot; the row says so.
- Folders of older Pi versions (`app-…`) are still not removed after an update, as before.
