# Muya — project rules for every coding agent

This file is the project's contract. `AGENTS.md` is a symlink to it, so Claude Code and Codex read
the same rules. Your own global rules still apply on top of it.

## What this repository holds

| Part | Where | Built with |
|---|---|---|
| **Muya 5 ("Native")** — what ships today | `native/app` (Swift/AppKit), `native/crates` (Rust: `muyad` broker + scheduler, `muya-ptyd` terminals, `muya-core` logic) | `bash native/app/build.sh`, `cargo` |
| **Classic Muya 4** — still the bridge and the MCP sidecar | `src/` (React/TS), `src-tauri/` (Rust/Tauri) | `npm`, `cargo` |

All new work goes into Muya 5 unless the operator says otherwise. Classic is the reference for how a
feature behaved: when Muya 5 is missing something, read classic's code before inventing anything.

## Read these before you touch anything

- `tasks/todo.md` — what is open, what shipped, with the evidence.
- `tasks/lessons.md` — mistakes already made here. They repeat; read them.
- `docs/prd-<feature>.md` + `.progress.md` — a feature's spec and its record. A new feature needs one
  before code.

## Build and test (Muya 5)

Every shell, from `native/`, or nothing links:

```bash
export PATH=/opt/homebrew/opt/zig@0.15/bin:$PATH
eval "$(bash scripts/ghostty-env.sh)"
```

- Swift app: `bash app/build.sh` · unit tests: `bash app/build.sh test`
- Rust: `cargo test --workspace --no-fail-fast` (seed `src-tauri/binaries/muya-ssh-mcp-aarch64-apple-darwin`
  into a fresh worktree first — it is gitignored and its absence breaks the build, not just the tests)
- A test daemon runs under a throwaway `HOME`, but it still finds the host's `opencode` through fixed install
  paths, and a real opencode can take 20 s to fail there. The `muyad` test harnesses that list agent sessions
  install a stand-in (`<home>/.opencode/bin/opencode` printing `[]`; first on `PATH` too when the daemon
  inherits it); a new harness needs the same.
  Socket read timeouts across many `muyad` suites at once mean a harness lacks it: time
  `HOME=$(mktemp -d) opencode session list --format json` — it should answer in well under a second.
- Live checks: `native/app/verify-*.sh` — each starts its own throwaway stack (own `HOME`, own sockets)
  and drives the real app through a debug socket. A change to a surface is not done until its verify
  script passes; if none covers it, write one.

## Hard rules

- **Never kill or restart the operator's running Muya** (`/Applications/Muya.app`, `Muya Native`,
  `muyad`, `muya-ptyd`). No `pkill -f muya`. Test with your own dev stack under a throwaway `HOME`.
- **Never publish a release unless the operator says so in that conversation.** "Is it ready" is not
  permission.
- **Never bypass git-verify**; no absolute home-directory paths, no private information in anything committed.
- **Version = one patch step above the last release** (5.0.9 → 5.0.10). Minor/major only on request.
  `bash scripts/check-version.sh` is the gate.
- Prove it live before calling it done: a green test suite is not a working feature.

## Git remote and pushing

- `origin` is reached over SSH through a host alias in the operator's `~/.ssh/config`; agents can fetch.
- An agent's `git push` to it passes the company security plugin only after the operator has typed `/gf-scope personal` for
  this repo; only the human may declare a scope. Run the push as a command of its own, or the plugin cannot see where it goes.
- `bash scripts/push-branch.sh [--check|--yes] [<branch>]` checks a branch (identity, home folder paths, keys, no force),
  pushes it and proves that it arrived. In an agent session it only checks and names the push command.
- Releases are cut on the operator's other Mac, which only sees what has been pushed.

## UI and design (L65, enforced)
- Build every new dialog, form or settings row from `src/components/modalKit.tsx` (ModalShell, Segmented, Switch, and the label/helper/input/button styles), the same parts SettingsModal uses. Copy SettingsModal's row markup: bold 13px title, helper line, control on the right.
- Never mix style systems (for example `sshStyles` together with modalKit). Colors only via `var(--token)`. UI text in English.
- Before saying a UI change is done:
  1. Add mock handlers in `src/mock/`.
  2. Open `http://localhost:1420/?mock=1` with Playwright, in both dark and light.
  3. Look at the screenshots and compare them with SettingsModal.

## Running and testing — classic
- Never kill the installed Muya. Only `target/debug/muya` dev instances may be stopped, by that path. Run dev instances with a fake `HOME`.
- The sidecar agents use is built from `native/crates/muya-mcp` (`cargo build -p muya-mcp --bin muya-ssh-mcp`, from `native/`). Classic's copy under `src-tauri/src/bin` is only the parity oracle: never edit it for a feature, and `cargo build` there copies the prebuilt `binaries/muya-ssh-mcp-*`.
- Check full suites before a release: `cargo test --lib` (in src-tauri), `npx tsc --noEmit`, `npm test -- --run`.

## Release — classic Muya 4 only
- **Version = one patch step above the last release** (4.1.1 → 4.1.2), even for big features. Minor/major only when the operator asks (`MUYA_VERSION_BUMP=minor|major`). Run the `release-version-check` agent or `bash scripts/check-version.sh` before bumping and building. The release scripts and the project hook (`.claude/hooks/release-version-guard.sh`) refuse a wrong number (L67).
- Bump the version in `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` and `package.json`, and add a `CHANGELOG.md` entry.
- Bump `claude-plugin/muya-mcp/.claude-plugin/plugin.json` when the skill docs change.
- Then run `bash scripts/build-sign-notarize.sh` and `bash scripts/publish-release.sh` (on main).
- New features need a mini-PRD (`docs/prd-<feature>.md` + `.progress.md`) before code.

## Release — Muya 5

`native/scripts/release-v5.sh` builds, signs and notarizes (it publishes nothing), then
`MUYA_PUBLISH_CONFIRM=yes bash native/scripts/publish-v5.sh` publishes. Before publishing: bump the
version in `package.json`, `src-tauri/tauri.conf.json` and `src-tauri/Cargo.toml`, refresh
`src-tauri/Cargo.lock` (`cargo update -p muya --offline`), write the `CHANGELOG.md` entry for users,
run the pre-release checks with their numbers, and push the squashed commit to `main` **before** the
release is created. Open the finished package and look inside it — a correct version, signature and
checksum say nothing about what is in the bundle.
