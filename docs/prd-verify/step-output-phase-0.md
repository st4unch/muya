# Step Output — Phase: phase-0 (PRD `docs/prd-update-keeps-sessions.md`)

> Append-only. Each implementation/fix round is added as a new `## Retry N` block. Do not delete earlier retries.
> Created by Claude · Classification: INTERNAL

---

## Retry 0

**Date:** 2026-12-06
**Subagent:** devops-engineer (model claude-opus-5-5)
**Deliverable:** P0.1 · **AC:** AC46

### Result
- [x] AC46 — `PASS spike handoff under launchd`, `PASS spike cleaned up` (plus `PASS production untouched`), exit 0.
- Observed sub-case: **`exec=ok reregister=isolated relaunch=new`** → no Phase 0 failure branch applies; the live path (Phase 1 as designed) is unblocked. The progress file is not updated by this step: whoever owns it records the sub-case before Phase 1 starts (§2.2).

### Changed files
| File | Change |
|---|---|
| `native/spikes/hello-bundle/run-launchd-spike.sh` | new — the AC46 script (build old/new, install, register, hold, trash+swap, step (i), relaunch probe, step (ii), trap cleanup with assertions) |
| `native/spikes/hello-bundle/daemons/src/bin/muya-ptyd.rs` | `hold` / `state` / `handoff <exe>` requests; D20 exec primitive (`POSIX_SPAWN_SETEXEC \| CLOEXEC_DEFAULT \| SETSIGMASK`, inherit list stdio+listener+master, `FD_CLOEXEC` cleared just before, all signals blocked, 3 tries 50 ms apart); `--adopt` start that takes the inherited listener without re-binding; peers checked with `muya_peer::verify` and required to be `Trust::Signed`; compiled-in `SPIKE_BUILD_MARKER` |
| `native/spikes/hello-bundle/daemons/src/bin/muyad.rs` | build marker in log and `hello` |
| `native/spikes/hello-bundle/daemons/Cargo.toml`, `Cargo.lock` | path dep `muya-peer`; empty `[workspace]` (the crate did not build any more: it sits under the `native/` workspace without being a member) |
| `native/spikes/hello-bundle/app/main.swift` | `--ptyd <request>`, `--pidpath <pid>` (kernel `proc_pidpath`), `--reregister-muyad` (unregister + register of the muyad plist only, like `Onboarding.reregister(only:)`) |
| `native/spikes/hello-bundle/build.sh` | `--out DIR`, `SPIKE_SIGN_IDENTITY` (the keychain holds two Developer ID Application identities of the team; `codesign -s "Developer ID Application"` fails with "ambiguous", checked on a scratch file), `SPIKE_BUILD_MARKER`, path remap for `native/crates` |
| `.claude/agent-memory/devops-engineer/{memory.md,journal.md}`, `.claude/agent-memory/_standup.md` | new agent memory + journal; standup entry for @software-architect |
| `native/spikes/exec-inplace/{execve-pty.c,setexec-inherit.c,run.sh,README.md}` | new — the two unsigned §10 spikes, recovered from the session scratchpad and cleaned up; one-line run comment in each file |

### Commands run
```
bash native/spikes/exec-inplace/run.sh
bash native/spikes/hello-bundle/run-launchd-spike.sh      # run 1: false FAIL (see Decisions), run 2: PASS
```

### Output — unsigned spikes (macOS 26.7.2, 25G332)
```
== execve-pty
stage1 pid=66867 child=66872 threads=8
same_pid=yes
shm_handoff=session-table-v1
pty_read_after_exec=ok
tiocswinsz=0
waitpid_child=yes status=7
== setexec-inherit 0
threads=0
with FD_CLOEXEC on the master: rc=9 (Bad file descriptor)
same_pid=yes master_inherited=yes unlisted_fd=closed child_reaped=yes status=7
== setexec-inherit 6
threads=6
with FD_CLOEXEC on the master: rc=9 (Bad file descriptor)
same_pid=yes master_inherited=yes unlisted_fd=closed child_reaped=yes status=7
```

### Output — AC46 (run 2)
```
== preflight (production jobs: com.staunch.muya.muyad=53937 com.staunch.muya.ptyd=53942 )
  signing with Developer ID Application (7PG95YYJ64), identity 4E168557…
== build old and new
  muya-ptyd cdhash old=fe1ac1ff053fb5cf7989e78f6e0aaf92ad5fd604 new=38a94566c6b5988b53e50ea13e68319b725de5ff
  ok   old and new bundles differ
  ok   old muya-ptyd: hardened runtime, team 7PG95YYJ64
  ok   new muya-ptyd: hardened runtime, team 7PG95YYJ64
== install old and register
com.staunch.muya.spike.ptyd.plist: registered
com.staunch.muya.spike.muyad.plist: registered
com.staunch.muya.spike.ptyd.plist: enabled
com.staunch.muya.spike.muyad.plist: enabled
  held child=72861
  before: {"pid":72835,"marker":"old","exe":"~/Library/Application Support/MuyaSpikeHandoff/install/MuyaSpike.app/Contents/MacOS/muya-ptyd","adopted":false,"listener_fd":3,"child":72861,"child_ours":true,"pty_echo":"ok","peer_pid":72868,"peer_trust":"Signed"}
  ptyd pid=72835 path=~/Library/Application Support/MuyaSpikeHandoff/install/MuyaSpike.app/Contents/MacOS/muya-ptyd; muyad pid=72836; child=72861 ppid=72835
  ok   old ptyd runs and its PTY echoes
== trash old, install new at the same path
  after the swap: ptyd path=~/Library/Application Support/MuyaSpikeHandoff/trash/MuyaSpike.app/Contents/MacOS/muya-ptyd; muyad path=~/Library/Application Support/MuyaSpikeHandoff/trash/MuyaSpike.app/Contents/MacOS/muyad
== step (i): ptyd handoff in place
  reply: exec ~/Library/Application Support/MuyaSpikeHandoff/install/MuyaSpike.app/Contents/MacOS/muya-ptyd
  after: {"pid":72835,"marker":"new","exe":"~/Library/Application Support/MuyaSpikeHandoff/install/MuyaSpike.app/Contents/MacOS/muya-ptyd","adopted":true,"listener_fd":3,"child":72861,"child_ours":true,"pty_echo":"ok","peer_pid":72954,"peer_trust":"Signed"}
  ok   launchctl still shows the ptyd job with the same pid (pid 72835 -> 72835)
  ok   proc_pidpath is the new path and the new image runs (marker=new)
  ok   held child pid unchanged and still ptyd's child
  ok   PTY master inherited and usable (ok)
  ok   listener inherited, socket not re-bound
  ok   signed client passes muya_peer::verify on the inherited listener (trust=Signed)
  ok   negative control: an unsigned-by-team client is refused (refused: peer pid 73017 is not one of ["com.staunch.muya.spike.muyad", "com.stau)
  kernel cdhash of pid 72835: 38a94566c6b5988b53e50ea13e68319b725de5ff (new=38a94566c6b5988b53e50ea13e68319b725de5ff)
== relaunch of muyad after its old-copy process dies
  muyad pid=72836 path=~/Library/Application Support/MuyaSpikeHandoff/trash/MuyaSpike.app/Contents/MacOS/muyad
  relaunched pid=73040 path=~/Library/Application Support/MuyaSpikeHandoff/install/MuyaSpike.app/Contents/MacOS/muyad marker=new
== step (ii): re-register the muyad agent only
com.staunch.muya.spike.muyad.plist: unregistered
com.staunch.muya.spike.muyad.plist: registered
com.staunch.muya.spike.muyad.plist: enabled
  muyad pid 73040 -> 73064 path=~/Library/Application Support/MuyaSpikeHandoff/install/MuyaSpike.app/Contents/MacOS/muyad
  ptyd after: {"pid":72835,"marker":"new","exe":"~/Library/Application Support/MuyaSpikeHandoff/install/MuyaSpike.app/Contents/MacOS/muya-ptyd","adopted":true,"listener_fd":3,"child":72861,"child_ours":true,"pty_echo":"ok","peer_pid":73126,"peer_trust":"Signed"}
  ok   ptyd pid unchanged by the muyad re-register (72835 -> 72835)
  ok   held session survives the re-register
== cleanup
com.staunch.muya.spike.ptyd.plist: unregistered
com.staunch.muya.spike.muyad.plist: unregistered
  daemon logs:
    1796510712005 pid=72836 marker=old listening after 787 us, team=Some("7PG95YYJ64")
    1796510716297 pid=73040 marker=new listening after 543 us, team=Some("7PG95YYJ64")
    1796510716902 pid=73064 marker=new listening after 446 us, team=Some("7PG95YYJ64")
    1796510711912 pid=72835 marker=old exe=~/Library/Application Support/MuyaSpikeHandoff/install/MuyaSpike.app/Contents/MacOS/muya-ptyd adopted=None listening after 568 us, team=Some("7PG95YYJ64")
    1796510712754 pid=72835 marker=old handoff to ~/Library/Application Support/MuyaSpikeHandoff/install/MuyaSpike.app/Contents/MacOS/muya-ptyd
    1796510712908 pid=72835 marker=new exe=~/Library/Application Support/MuyaSpikeHandoff/install/MuyaSpike.app/Contents/MacOS/muya-ptyd adopted=Some("~/Library/Application Support/MuyaSpikeHandoff/install/MuyaSpike.app/Contents/MacOS/muya-ptyd --adopt listener=3 master=6 child=72861 from-marker=old") listening after 68 us, team=Some("7PG95YYJ64")
    1796510716067 pid=72835 refused: peer pid 73017 is not one of ["com.staunch.muya.spike.muyad", "com.staunch.muya.spike"] signed by our team

exec=ok reregister=isolated relaunch=new
PASS spike handoff under launchd
PASS spike cleaned up
PASS production untouched
```

### Decisions
- **Trash:** a trash directory owned by the script on the same volume (a rename, which is what `NSFileManager.trashItem` does on one volume), not `~/.Trash`: deleting from the real Trash can hit TCC and break the cleanup assertion. Trash-specific behaviour was not exercised.
- **relaunch probe before step (ii):** the spike muyad (pid read from the spike label) is sent SIGTERM *before* any re-register, so the answer is launchd's own choice of image. It came back from the **new** copy at the install path (`proc_pidpath` and compiled marker agree): launchd resolves `BundleProgram` by path when it relaunches, it does not follow the moved inode.
- **Run 1** printed `FAIL ... hardened runtime` for both bundles: `codesign | grep -q` under `pipefail` fails on SIGPIPE. The signature had `flags=0x10000(runtime)`; the check now greps a captured variable. All other run-1 results were identical to run 2 (`exec=ok reregister=isolated relaunch=new`).
- **Negative control** added to step (i): `/usr/bin/nc` (Apple-signed, not our team) is refused on the inherited listener, so `peer_trust=Signed` is not a fallback artefact.
- **Kernel identity after the exec:** `codesign -dvvv <pid>` reports the **new** cdhash for the same pid.
- **Safety:** only `com.staunch.muya.spike.*` touched (every bootout goes through a label guard; none was needed — `SMAppService.unregister` from the new copy removed both jobs, including the ptyd job registered by the old copy). The production `com.staunch.muya.muyad` / `.ptyd` pids were identical before and after both runs. No keychain prompt; codesign used the existing identity by hash.
- **Scope of the observations:** two runs on macOS 26.7.2; bundle installed under `~/Library/Application Support/MuyaSpikeHandoff` (not `/Applications`); the old copy renamed into an owned dir. Order: exec (i) → SIGTERM of the old-copy muyad and relaunch → muyad-only re-register (ii). `reregister=isolated` was therefore measured with ptyd already on the new image and muyad already relaunched from the new copy; the real update re-registers muyad while ptyd may still be on the old image — not covered here.
- **Spike processes after cleanup:** the script asserts both labels unloaded and the held child gone; a separate `pgrep -lf MuyaSpikeHandoff` after run 2 found no process.
- **Not tested:** the real `~/.Trash`; a notarized (stapled) bundle; a multi-threaded ptyd busy in I/O at the moment of the exec (the spike ptyd had only its accept and connection threads); the BTM database entry after unregister (`sfltool` not run).
