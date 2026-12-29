//! The daemon-side restore (PRD update-keeps-sessions P2.2, P2.5, D5, D18, D19): entries ptyd no longer holds are
//! respawned by `muyad` with their old UUID, in their folder, with the stored output above the new program.

use crate::registry::{self, Cause, Entry, Kind, Registry, State};
use crate::{Muyad, Phase, handoff, registry_now};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// §2.1: spawns in flight at once; there is no cap on the total.
pub const RESTORE_PARALLELISM: usize = 4;
/// Size a restored session starts with; the app resizes it to its view when it shows it.
const COLS: u16 = 120;
const ROWS: u16 = 30;
/// A handoff that failed this close before the teardown caused the loss (reply window + re-link window, rounded up).
const HANDOFF_CAUSE_WINDOW_MS: u64 = 60_000;
/// The log line a test counts to assert the parallelism bound (AC63).
pub const IN_FLIGHT_LOG: &str = "muyad: restore: spawning";

#[derive(Debug, Default)]
pub struct Runtime {
    running: bool,
    in_flight: usize,
    max_in_flight: usize,
    /// `begin_spawn` wins in this process: the spawn attempts a negative control counts.
    attempts: u64,
    not_restored: Vec<String>,
}

impl Runtime {
    /// Non-zero while a pass runs or a claimed spawn is in flight: not idle for the D7 replacement.
    pub(crate) fn busy(&self) -> usize {
        usize::from(self.running) + self.in_flight
    }
}

// ---- pure parts ----------------------------------------------------------------------------------------------------

/// The hook wins, then a failed handoff, then another boot session than the one the registry was last linked in. Only a
/// registry without that fact (an older build wrote it) is judged by the clock, which a power cut can leave wrong.
pub fn classify(forced: Option<Cause>, handoff_failed: bool, rebooted: Option<bool>, boot_ms: Option<u64>, teardown_ms: Option<u64>) -> Cause {
    if let Some(c) = forced {
        return c;
    }
    if handoff_failed {
        return Cause::HandoffFailed;
    }
    match (rebooted, boot_ms, teardown_ms) {
        (Some(true), ..) => Cause::Reboot,
        (None, Some(b), Some(t)) if b > t => Cause::Reboot,
        _ => Cause::PtydLost,
    }
}

/// D19: a death is a loss of live sessions; a planned handoff or idle replacement is not one, and neither is a boot.
pub fn counts_as_death(lost_live: bool, end: Option<registry::LinkEnd>, cause: Cause) -> bool {
    lost_live && end != Some(registry::LinkEnd::Planned) && cause != Cause::Reboot
}

/// AS8: only an explicit `"resumeOnLaunch": false` opts out; a missing key or file restores.
pub fn resume_on_launch(prefs: Option<&Path>) -> Option<bool> {
    let bytes = std::fs::read(prefs?).ok()?;
    serde_json::from_slice::<Value>(&bytes).ok()?.get("resumeOnLaunch")?.as_bool()
}

/// Automatic restore is held back by suspension (D19) and, for a reboot only, by the opt-out (AS8).
pub fn offered(pass: Option<&registry::Pass>, pending: usize, opt_out: bool) -> bool {
    let Some(p) = pass else { return false };
    pending > 0 && !p.released && (p.suspended || (p.cause == Cause::Reboot && opt_out))
}

pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The app's Codex mode table (`NewAgentCommand.codexModes`): the flags follow from the annotated mode, so the stored
/// argv stays `codex resume <id>` (AC56).
pub fn codex_flags(mode: Option<&str>) -> &'static str {
    match mode {
        Some("readOnly") => "--sandbox read-only --ask-for-approval on-request",
        Some("workspace") => "--sandbox workspace-write --ask-for-approval on-request",
        Some("review") => "--approve-for-me",
        Some("bypass") => "--dangerously-bypass-approvals-and-sandbox",
        _ => "",
    }
}

/// The app's opencode mode table (`NewAgentCommand.opencodeBase`): the env override and flag follow from the annotated mode,
/// so the stored argv stays `opencode --session <id>`.
pub fn opencode_env_flag(mode: Option<&str>) -> (Option<&'static str>, &'static str) {
    match mode {
        Some("ask") => (Some("{\"edit\":\"ask\",\"bash\":\"ask\"}"), ""),
        Some("acceptEdits") => (Some("{\"edit\":\"allow\",\"bash\":\"ask\"}"), ""),
        Some("plan") => (None, " --agent plan"),
        Some("bypass") => (None, " --auto"),
        _ => (None, ""),
    }
}

/// The login shell's resume command from allow-listed tokens; `Ok(None)` = a plain shell. `Err` (`argv_refused`): the
/// facts are not `authentic` ([`facts_authentic`]) or fail the allow-list now, and the caller restores a plain shell.
pub fn resume_command(e: &Entry, codex_bin: Option<&str>, authentic: bool) -> Result<Option<String>, String> {
    resume_command_with(e, None, codex_bin, false, None, false, authentic)
}

/// `claude_bin`: the installation Muya uses everywhere else. An older one may come first on the PATH of the shell.
pub fn resume_command_with(e: &Entry, claude_bin: Option<&str>, codex_bin: Option<&str>, codex_no_daemon: bool, opencode_bin: Option<&str>, opencode_standalone: bool, authentic: bool) -> Result<Option<String>, String> {
    let Some(argv) = &e.resume_argv else { return Ok(None) };
    if e.kind == Kind::Shell {
        return Ok(None);
    }
    if !authentic {
        return Err("resume facts were not written by sessions.annotate (no valid MAC)".into());
    }
    let a = registry::Annotate { uuid: e.uuid.clone(), kind: e.kind, agent_session_id: e.agent_session_id.clone(), permission_mode: e.permission_mode.clone(), resume_argv: Some(argv.clone()) };
    registry::validate(&a)?;
    Ok(Some(match e.kind {
        Kind::Codex => {
            let id = argv.last().expect("validated");
            // npm installs Codex as a Node launcher: its folder joins PATH, as `NewAgentCommand.codexBase` does.
            let bin = match codex_bin {
                Some(p) if p.starts_with('/') => {
                    let dir = Path::new(p).parent().map_or_else(String::new, |d| d.to_string_lossy().into_owned());
                    format!("env PATH={}:\"$PATH\" {}", quote(&dir), quote(p))
                }
                _ => "codex".to_owned(),
            };
            let flags = codex_flags(e.permission_mode.as_deref());
            let no_daemon = if codex_no_daemon { muya_core::codex::NO_DAEMON_FLAG } else { "" };
            let id = quote(id);
            [bin.as_str(), "resume", no_daemon, flags, id.as_str()].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
        }
        Kind::Opencode => {
            let id = argv.last().expect("validated");
            let bin = match opencode_bin {
                Some(p) if p.starts_with('/') => quote(p),
                _ => "opencode".to_owned(),
            };
            let (env, flag) = opencode_env_flag(e.permission_mode.as_deref());
            let prefix = env.map_or_else(String::new, |j| format!("env OPENCODE_PERMISSION={} OPENCODE_CONFIG_CONTENT={} ", quote(j), quote(&format!(r#"{{"permission":{j}}}"#))));
            // `--standalone` (only where the installed opencode lists it) keeps the agent's MCP servers inside the tab, so Muya can tell the caller.
            format!("{prefix}{}", muya_core::opencode::tui_command(&bin, Some(&quote(id)), opencode_standalone, flag))
        }
        _ => {
            let program = claude_bin.filter(|p| p.starts_with('/')).unwrap_or(&argv[0]);
            std::iter::once(program).chain(argv[1..].iter().map(String::as_str)).map(quote).collect::<Vec<_>>().join(" ")
        }
    }))
}

/// `ExitDiag.launchArgv` of the app: the login shell runs the command (the user's PATH from the rc files), then the
/// tab stays a login shell even when the resume fails, so the error is on screen rather than a closed tab.
/// The entry's MAC verifies under a key still in the scrollback ring; no key, no MAC or a mismatch is `false`.
pub fn facts_authentic(hub: Option<&crate::scrollback_host::Hub>, e: &Entry) -> bool {
    let (Some(h), Some((id, tag))) = (hub, e.facts_mac.as_deref().and_then(registry::parse_mac)) else { return false };
    h.facts_verify(id, &registry::resume_facts(e), &tag)
}

pub fn launch_argv(shell: &str, command: &str) -> Vec<String> {
    let tail = "; exec \"${SHELL:-/bin/sh}\" -l";
    let base = Path::new(shell).file_name().and_then(|b| b.to_str()).unwrap_or("");
    let script = if ["zsh", "bash", "sh"].contains(&base) { format!("{command}{tail}") } else { format!("exec /bin/sh -c {}", quote(&format!("{command}{tail}"))) };
    vec![shell.to_owned(), "-l".into(), "-i".into(), "-c".into(), script]
}

/// `kern.boottime` in ms since the epoch.
pub fn boot_time_ms() -> Option<u64> {
    let mut tv: libc::timeval = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::timeval>();
    let name = c"kern.boottime";
    let rc = unsafe { libc::sysctlbyname(name.as_ptr(), (&mut tv as *mut libc::timeval).cast(), &mut len, std::ptr::null_mut(), 0) };
    (rc == 0 && tv.tv_sec > 0).then(|| tv.tv_sec as u64 * 1000 + tv.tv_usec as u64 / 1000)
}

/// Names this boot; macOS makes a new one at every start of the machine.
pub fn boot_session() -> Option<String> {
    let mut buf = [0u8; 64];
    let mut len = buf.len();
    let rc = unsafe { libc::sysctlbyname(c"kern.bootsessionuuid".as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    let s = std::str::from_utf8(buf.get(..len)?).ok()?.trim_end_matches('\0');
    (rc == 0 && !s.is_empty()).then(|| s.to_owned())
}

// ---- the engine ----------------------------------------------------------------------------------------------------

enum Outcome {
    Skipped,
    Restored,
    Failed(&'static str),
}

impl Muyad {
    pub fn set_prefs_path(&self, p: &Path) {
        *self.prefs_path.lock().unwrap() = Some(p.to_owned());
    }

    fn hook_disable_durable_restore(&self) -> bool {
        #[cfg(feature = "test-hooks")]
        return self.hooks.lock().unwrap().disable_durable_restore;
        #[cfg(not(feature = "test-hooks"))]
        false
    }

    fn hook_restore_cause(&self) -> Option<Cause> {
        #[cfg(feature = "test-hooks")]
        return self.hooks.lock().unwrap().restore_cause.as_deref().and_then(Cause::parse);
        #[cfg(not(feature = "test-hooks"))]
        None
    }

    /// After a link's reconcile: names the cause of a new loss, counts a D19 death, opens or extends the pass.
    pub(crate) fn judge_loss(&self, r: &Registry, rec: &registry::Reconciled, end: Option<registry::LinkEnd>) {
        let (_, _, pending) = r.counts();
        if rec.newly_pending.is_empty() && pending == 0 {
            if !rec.not_restored.is_empty() {
                r.drop_entries(&rec.not_restored);
            }
            return;
        }
        let teardown = rec.teardown.map(|(t, _)| t);
        let latch = self.latch();
        let handoff_failed = self.phase() == Phase::Handoff
            || self.handoff_failed_at_start.swap(false, Ordering::SeqCst)
            || teardown.zip(latch.as_ref()).is_some_and(|(t, l)| l.handoff_failed_since(t.saturating_sub(HANDOFF_CAUSE_WINDOW_MS)));
        let cause = classify(self.hook_restore_cause(), handoff_failed, rec.rebooted, boot_time_ms(), teardown);
        let mut suspend = false;
        if counts_as_death(!rec.lost_live.is_empty(), end, cause) {
            match latch.map(|l| l.record_death(registry_now())) {
                Some(Ok(n)) => {
                    suspend = n >= handoff::DEATHS_TO_SUSPEND;
                    eprintln!("muyad: ptyd death {n} within 10 minutes{}", if suspend { ": automatic restore suspended" } else { "" });
                }
                Some(Err(e)) => eprintln!("muyad: ptyd death not recorded: {e}"),
                None => {}
            }
        }
        if !rec.newly_pending.is_empty() {
            eprintln!("muyad: {} sessions lost ({cause:?})", rec.newly_pending.len());
        }
        r.note_pending(cause, &rec.newly_pending, suspend);
        self.restore.lock().unwrap().not_restored.extend(rec.not_restored.iter().cloned());
    }

    /// `restore.begin` (`explicit` = `restore.now`, the `Restore now` button): starts one pass unless it is held back.
    pub fn restore_begin(self: &Arc<Self>, explicit: bool) -> Result<Value, String> {
        if self.hook_disable_durable_restore() {
            eprintln!("muyad: test hook: durable restore disabled");
            return Ok(json!({ "total": 0, "started": false, "disabled": true }));
        }
        let r = self.registry().ok_or("this muyad keeps no registry")?;
        if r.unreadable() {
            return Err("the session registry is unreadable (written by a newer build)".into());
        }
        if self.upgrading.load(Ordering::SeqCst) {
            return Ok(json!({ "total": 0, "started": false, "reason": "upgrading" }));
        }
        self.ensure_link().map_err(|e| format!("PtydUnavailable: {e}"))?;
        if !self.ptyd_keeps_uuids() {
            return Ok(json!({ "total": 0, "started": false, "reason": "legacy_ptyd" }));
        }
        if explicit {
            r.release();
        }
        let (total, _, pending) = r.counts();
        if pending == 0 {
            return Ok(json!({ "total": total, "started": false }));
        }
        if offered(r.pass().as_ref(), pending, self.opt_out()) {
            return Ok(json!({ "total": total, "started": false, "offered": true }));
        }
        {
            let mut rt = self.restore.lock().unwrap();
            if rt.running {
                return Ok(json!({ "total": total, "started": false, "running": true }));
            }
            rt.running = true;
        }
        let me = self.clone();
        let spawned = std::thread::Builder::new().name("restore".into()).spawn(move || {
            me.run_pass();
            me.restore.lock().unwrap().running = false;
        });
        if let Err(e) = spawned {
            self.restore.lock().unwrap().running = false;
            return Err(format!("restore not started: {e}"));
        }
        Ok(json!({ "total": total, "started": true }))
    }

    /// A second pass beside a running one, as a muyad racing its successor would run it: only the claim keeps them apart.
    #[cfg(feature = "test-hooks")]
    pub fn restore_pass_now(self: &Arc<Self>) {
        self.run_pass();
    }

    fn opt_out(&self) -> bool {
        resume_on_launch(self.prefs_path.lock().unwrap().as_deref()) == Some(false)
    }

    /// Driven by registry state, not by the last reconcile: the claim (`begin_spawn`) is the only gate a spawn passes.
    fn run_pass(self: &Arc<Self>) {
        let Some(r) = self.registry() else { return };
        let hub = self.scrollback_hub();
        // AC27: one bounded wait for the whole pass, never one per session.
        if let Some(h) = &hub {
            h.wait_key(muya_core::scrollback::KEY_WAIT);
        }
        let codex_bin = std::sync::OnceLock::new();
        loop {
            let failed: Vec<String> = r.pass().map(|p| p.failed.into_iter().map(|f| f.uuid).collect()).unwrap_or_default();
            let all = r.entries();
            let mut queue: Vec<Entry> = all.iter().filter(|e| e.state == State::PendingRestore && !failed.contains(&e.uuid)).cloned().collect();
            if queue.is_empty() {
                break;
            }
            let live: Vec<registry::Ident> = all.iter().filter(|e| e.state == State::Live).map(ident).collect();
            let cands: Vec<registry::Ident> = queue.iter().map(ident).collect();
            let dups = registry::dedupe(&cands, &live);
            let mut keep = Vec::new();
            for (e, d) in queue.drain(..).zip(dups) {
                match d {
                    // P2.3: its conversation already runs in a live session; restoring it would resume it twice.
                    Some(why) => {
                        eprintln!("muyad: restore: {} duplicates a live session ({why:?}); not restored", e.uuid);
                        if r.remove_if_idle(&e.uuid).is_ok()
                            && let Some(h) = &hub
                        {
                            h.discard(&e.uuid);
                        }
                    }
                    None => keep.push(e),
                }
            }
            let next = AtomicUsize::new(0);
            let progress = AtomicUsize::new(0);
            let abort = std::sync::atomic::AtomicBool::new(false);
            std::thread::scope(|s| {
                for _ in 0..RESTORE_PARALLELISM.min(keep.len()) {
                    s.spawn(|| {
                        while !abort.load(Ordering::SeqCst) {
                            let i = next.fetch_add(1, Ordering::SeqCst);
                            let Some(e) = keep.get(i) else { return };
                            match self.restore_one(&r, hub.as_deref(), e, &codex_bin) {
                                Outcome::Skipped => {}
                                Outcome::Restored => {
                                    progress.fetch_add(1, Ordering::SeqCst);
                                }
                                Outcome::Failed(reason) => {
                                    progress.fetch_add(1, Ordering::SeqCst);
                                    if reason == "ptyd_unavailable" {
                                        abort.store(true, Ordering::SeqCst);
                                    }
                                }
                            }
                        }
                    });
                }
            });
            if abort.load(Ordering::SeqCst) || progress.load(Ordering::SeqCst) == 0 {
                break;
            }
        }
        let gone = std::mem::take(&mut self.restore.lock().unwrap().not_restored);
        if !gone.is_empty() {
            r.drop_entries(&gone);
        }
        let (total, done, pending) = r.counts();
        eprintln!("muyad: restore pass ended: {done} of {total} done, {pending} pending");
    }

    fn restore_one(self: &Arc<Self>, r: &Registry, hub: Option<&crate::scrollback_host::Hub>, e: &Entry, codex_bin: &std::sync::OnceLock<Option<String>>) -> Outcome {
        if !r.begin_spawn(&e.uuid) {
            return Outcome::Skipped;
        }
        let n = {
            let mut rt = self.restore.lock().unwrap();
            rt.in_flight += 1;
            rt.attempts += 1;
            rt.max_in_flight = rt.max_in_flight.max(rt.in_flight);
            rt.in_flight
        };
        eprintln!("{IN_FLIGHT_LOG} {} ({n} in flight)", e.uuid);
        #[cfg(feature = "test-hooks")]
        {
            let pause = self.hooks.lock().unwrap().restore_spawn_pause;
            std::thread::sleep(pause);
        }
        let result = self.respawn(hub, e, codex_bin);
        self.restore.lock().unwrap().in_flight -= 1;
        match result {
            Ok(refused) => {
                if let Some(why) = refused {
                    eprintln!("muyad: restore: {}: resume argv refused ({why}); restored as a shell", e.uuid);
                    r.fail(&e.uuid, "argv_refused");
                }
                Outcome::Restored
            }
            Err(err) => {
                let reason = if crate::is_ptyd_unavailable(&err) { "ptyd_unavailable" } else { "spawn_failed" };
                eprintln!("muyad: restore: {} not restored ({reason}): {err}", e.uuid);
                r.spawn_failed(&e.uuid);
                if reason == "spawn_failed" {
                    r.fail(&e.uuid, reason);
                }
                Outcome::Failed(reason)
            }
        }
    }

    /// Claimed already. `Ok(Some(why))` = restored as a plain shell because the resume argv was refused.
    fn respawn(self: &Arc<Self>, hub: Option<&crate::scrollback_host::Hub>, e: &Entry, codex_bin: &std::sync::OnceLock<Option<String>>) -> std::io::Result<Option<String>> {
        self.retire_stale(&e.uuid);
        // Read before the spawn: the new session's first base replaces the file (D24).
        let preload = hub.and_then(|h| {
            h.sync();
            h.read(&e.uuid)
        });
        let bin = if e.kind == Kind::Codex { codex_bin.get_or_init(|| muya_core::codex::usable().map(str::to_owned)).as_deref() } else { None };
        let claude = if e.kind == Kind::Claude { muya_core::agents::claude_usable() } else { None };
        let no_daemon = e.kind == Kind::Codex && muya_core::codex::no_daemon();
        let oc_bin = if e.kind == Kind::Opencode { muya_core::opencode::opencode_usable() } else { None };
        let oc_standalone = e.kind == Kind::Opencode && muya_core::opencode::opencode_standalone();
        let (argv, refused) = match resume_command_with(e, claude.as_deref(), bin, no_daemon, oc_bin.as_deref(), oc_standalone, facts_authentic(hub, e)) {
            Ok(Some(cmd)) => (launch_argv(&crate::login_shell(), &cmd), None),
            Ok(None) => (Vec::new(), None),
            Err(why) => (Vec::new(), Some(why)),
        };
        let cwd = if !e.cwd.is_empty() && Path::new(&e.cwd).is_dir() {
            e.cwd.clone()
        } else {
            // A missing folder may still belong to the extension; don't bypass its check with a home shell.
            if let Some(extension) = self.rpc.get().and_then(|r| r.extension()) {
                extension.argv_in(&e.cwd, Vec::new()).map_err(std::io::Error::other)?;
            }
            std::env::var("HOME").unwrap_or_else(|_| "/".into())
        };
        self.spawn_with(Some(e.uuid.clone()), argv, cwd, Vec::new(), COLS, ROWS, preload.map(|p| p.stream()))?;
        Ok(refused)
    }

    /// In-process leftovers: an exited terminal still shown under this UUID would close the restored entry when the
    /// app closes it, and its actor could still write the file. Stopped and forgotten before the read.
    fn retire_stale(&self, uuid: &str) {
        let stale: Vec<(u64, std::sync::mpsc::Sender<crate::actor::Cmd>)> = {
            let mut table = self.sessions.lock().unwrap();
            let ids: Vec<u64> = table.iter().filter(|(_, e)| e.info.uuid.as_deref() == Some(uuid)).map(|(id, _)| *id).collect();
            ids.into_iter().filter_map(|id| table.remove(&id).map(|e| (id, e.tx))).collect()
        };
        for (id, tx) in stale {
            let (reply, done) = std::sync::mpsc::channel();
            if tx.send(crate::actor::Cmd::Retire { reply }).is_ok() {
                let _ = done.recv_timeout(std::time::Duration::from_secs(5));
            }
            eprintln!("muyad: restore: retired exited session {id} of {uuid}");
        }
    }

    /// P2.5 for a session ptyd still holds: its stored output (no mode reset, no restored line, it never died) when a
    /// file exists; waits for the key at most [`muya_core::scrollback::KEY_WAIT`].
    pub(crate) fn stored_output(&self, uuid: &str) -> Option<(u64, Vec<u8>)> {
        let hub = self.scrollback_hub()?;
        let path = muya_core::scrollback::file_path(hub.dir(), uuid).ok()?;
        if !path.exists() {
            return None;
        }
        hub.wait_key(muya_core::scrollback::KEY_WAIT);
        hub.sync();
        let r = hub.read(uuid)?;
        let mut data = r.base;
        for (_, s) in r.segments {
            data.extend_from_slice(&s);
        }
        Some((r.end_seq, data))
    }

    /// `restore.status` (§2.1) plus `in_flight`; test builds add `max_in_flight` and `spawn_attempts`.
    pub fn restore_status(&self) -> Value {
        let output = self.scrollback_hub().map_or("unavailable", |h| h.output());
        let rt = self.restore.lock().unwrap();
        let (running, in_flight) = (rt.running, rt.in_flight);
        #[cfg(feature = "test-hooks")]
        let (max_in_flight, attempts) = (rt.max_in_flight, rt.attempts);
        drop(rt);
        let Some(r) = self.registry() else {
            #[allow(unused_mut)]
            let mut v = json!({ "pending": 0, "done": 0, "total": 0, "failed": [], "output": output, "suspended": false, "offered": false, "cause": null,
                "opted_out": false, "running": running, "in_flight": in_flight, "disabled": self.hook_disable_durable_restore() });
            #[cfg(feature = "test-hooks")]
            {
                v["max_in_flight"] = max_in_flight.into();
                v["spawn_attempts"] = attempts.into();
            }
            return v;
        };
        let (total, done, pending) = r.counts();
        let pass = r.pass();
        let opt_out = self.opt_out();
        #[allow(unused_mut)]
        let mut v = json!({
            "pending": pending,
            "done": done,
            "total": total,
            "failed": pass.as_ref().map(|p| p.failed.clone()).unwrap_or_default(),
            "output": output,
            "suspended": pass.as_ref().is_some_and(|p| p.suspended && !p.released),
            "offered": offered(pass.as_ref(), pending, opt_out),
            "cause": pass.as_ref().map(|p| p.cause),
            "opted_out": opt_out && pass.as_ref().is_some_and(|p| p.cause == Cause::Reboot),
            "running": running,
            "in_flight": in_flight,
            // The app reads `disabled` (RestoreLogic.swift); it is constant `false` without the hooks.
            "disabled": self.hook_disable_durable_restore(),
        });
        // Counters only the daemon tests assert on (AC63, idempotency): not part of the release wire.
        #[cfg(feature = "test-hooks")]
        {
            v["max_in_flight"] = max_in_flight.into();
            v["spawn_attempts"] = attempts.into();
        }
        v
    }

    /// `sessions.close {uuid}`: a running session closes like the app's Close; an entry with nothing running (pending,
    /// exited) is removed with its stored output. Explicit Close is the only removal (D18).
    pub fn close_by_uuid(self: &Arc<Self>, uuid: &str) -> Result<Value, String> {
        if !muya_proto::is_uuid(uuid) {
            return Err("BadRequest: uuid is not a session uuid".into());
        }
        let running = self.sessions.lock().unwrap().iter().find(|(_, e)| e.info.uuid.as_deref() == Some(uuid)).map(|(id, _)| *id);
        if let Some(id) = running {
            self.close_terminal(id)?;
            return Ok(json!({ "ok": true, "closed": "session", "id": id }));
        }
        let r = self.registry().ok_or("NoSuchSession: this muyad keeps no registry")?;
        r.remove_if_idle(uuid)?;
        if let Some(h) = self.scrollback_hub() {
            h.discard(uuid);
        }
        Ok(json!({ "ok": true, "closed": "entry" }))
    }
}

fn ident(e: &Entry) -> registry::Ident<'_> {
    registry::Ident { uuid: &e.uuid, agent_session_id: e.agent_session_id.as_deref(), cwd: &e.cwd }
}

/// The app's `prefs.json` under a home folder (`UIPrefs`, `PromptConfig::default_for`).
pub fn prefs_path_in(home: &Path) -> PathBuf {
    home.join("Library/Application Support/MuyaNative/prefs.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_death_is_only_an_unplanned_loss_of_live_sessions() {
        use registry::LinkEnd::{Lost, Planned};
        assert!(counts_as_death(true, Some(Lost(1)), Cause::PtydLost), "ptyd crash with live sessions");
        assert!(counts_as_death(true, None, Cause::HandoffFailed), "first link after a failed handoff");
        assert!(!counts_as_death(true, Some(Planned), Cause::PtydLost), "planned handoff or idle replacement");
        assert!(!counts_as_death(false, Some(Lost(1)), Cause::PtydLost), "only exited entries were lost");
        assert!(!counts_as_death(true, Some(Lost(1)), Cause::Reboot), "a boot is not a crash loop");
    }

    #[test]
    fn restore_cause_classification() {
        let t = Some(1_000);
        assert_eq!(classify(None, false, None, Some(2_000), t), Cause::Reboot, "boot after the teardown");
        assert_eq!(classify(None, false, None, Some(500), t), Cause::PtydLost, "daemons stopped and started without a boot");
        assert_eq!(classify(None, false, None, Some(2_000), None), Cause::PtydLost, "no reference point");
        assert_eq!(classify(None, false, None, None, t), Cause::PtydLost, "boot time unreadable");
        assert_eq!(classify(None, true, None, Some(2_000), t), Cause::HandoffFailed);
        assert_eq!(classify(Some(Cause::Reboot), true, None, Some(500), t), Cause::Reboot, "AC61 hook");
        assert_eq!(classify(None, false, Some(true), Some(500), t), Cause::Reboot, "another boot session: the clock does not matter");
        assert_eq!(classify(None, false, Some(true), None, None), Cause::Reboot);
        assert_eq!(classify(None, false, Some(false), Some(2_000), t), Cause::PtydLost, "same boot session, clock moved");
        assert!(boot_time_ms().is_some_and(|b| b < registry_now()), "kern.boottime is readable and in the past");
    }

    fn pass(cause: Cause, suspended: bool, released: bool) -> registry::Pass {
        registry::Pass { cause, at: 0, uuids: vec![], suspended, released, failed: vec![] }
    }

    /// AC61 / AC60 matrix: opt-out holds back a reboot only; suspension holds back any cause; `Restore now` releases.
    #[test]
    fn restore_opt_out_matrix() {
        for (cause, suspended, released, opt_out, want) in [
            (Cause::Reboot, false, false, true, true),
            (Cause::Reboot, false, false, false, false),
            (Cause::PtydLost, false, false, true, false),
            (Cause::HandoffFailed, false, false, true, false),
            (Cause::PtydLost, true, false, false, true),
            (Cause::PtydLost, true, true, false, false),
            (Cause::Reboot, false, true, true, false),
        ] {
            assert_eq!(offered(Some(&pass(cause, suspended, released)), 3, opt_out), want, "{cause:?} s={suspended} r={released} o={opt_out}");
        }
        assert!(!offered(Some(&pass(Cause::Reboot, true, false)), 0, true), "nothing pending, nothing offered");
        assert!(!offered(None, 3, true));
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("prefs.json");
        assert_eq!(resume_on_launch(Some(&p)), None, "no file");
        std::fs::write(&p, r#"{"appearance":"Dark"}"#).unwrap();
        assert_eq!(resume_on_launch(Some(&p)), None, "key absent: default restores");
        std::fs::write(&p, r#"{"resumeOnLaunch":false}"#).unwrap();
        assert_eq!(resume_on_launch(Some(&p)), Some(false));
        std::fs::write(&p, r#"{"resumeOnLaunch":true}"#).unwrap();
        assert_eq!(resume_on_launch(Some(&p)), Some(true));
    }

    fn entry(kind: Kind, mode: Option<&str>, argv: Option<&[&str]>) -> Entry {
        Entry {
            uuid: "0f1e2d3c-4b5a-4968-8776-a5b4c3d2e1f0".into(),
            id: None,
            pid: None,
            pid_started: None,
            ptyd_pid: None,
            ptyd_started: None,
            cwd: "/w".into(),
            kind,
            agent_session_id: Some("abc-1".into()),
            permission_mode: mode.map(str::to_owned),
            resume_argv: argv.map(|a| a.iter().map(|s| s.to_string()).collect()),
            state: State::PendingRestore,
            exited_at: None,
            facts_mac: None,
        }
    }

    #[test]
    fn restore_command_is_rebuilt_from_allow_listed_tokens() {
        let c = entry(Kind::Claude, Some("plan"), Some(&["claude", "--resume", "abc-1", "--permission-mode", "plan"]));
        assert_eq!(resume_command(&c, None, true).unwrap().unwrap(), "'claude' '--resume' 'abc-1' '--permission-mode' 'plan'");
        assert_eq!(resume_command_with(&c, Some("/opt/new one/claude"), None, false, None, false, true).unwrap().unwrap(), "'/opt/new one/claude' '--resume' 'abc-1' '--permission-mode' 'plan'");
        let b = entry(Kind::Claude, Some("bypass"), Some(&["claude", "--resume", "abc-1", "--dangerously-skip-permissions"]));
        assert!(resume_command(&b, None, true).unwrap().unwrap().ends_with("'--dangerously-skip-permissions'"));
        let x = entry(Kind::Codex, Some("readOnly"), Some(&["codex", "resume", "abc-1"]));
        assert_eq!(resume_command(&x, None, true).unwrap().unwrap(), "codex resume --sandbox read-only --ask-for-approval on-request 'abc-1'");
        assert_eq!(
            resume_command(&x, Some("/opt/n/bin/codex"), true).unwrap().unwrap(),
            "env PATH='/opt/n/bin':\"$PATH\" '/opt/n/bin/codex' resume --sandbox read-only --ask-for-approval on-request 'abc-1'"
        );
        let d = entry(Kind::Codex, None, Some(&["codex", "resume", "abc-1"]));
        assert_eq!(resume_command(&d, None, true).unwrap().unwrap(), "codex resume 'abc-1'");
        // A Codex that lists `--no-daemon` keeps its MCP servers inside the tab, so Muya can tell the caller.
        assert_eq!(resume_command_with(&d, None, None, true, None, false, true).unwrap().unwrap(), "codex resume --no-daemon 'abc-1'");
        assert_eq!(resume_command_with(&x, None, None, true, None, false, true).unwrap().unwrap(), "codex resume --no-daemon --sandbox read-only --ask-for-approval on-request 'abc-1'");
        // opencode: the env override and the flag follow from the annotated mode; the stored argv stays `opencode --session <id>`.
        let oc = |mode: Option<&str>| entry(Kind::Opencode, mode, Some(&["opencode", "--session", "abc-1"]));
        let run = |e: &Entry, bin: Option<&str>| resume_command_with(e, None, None, false, bin, false, true).unwrap().unwrap();
        let run_sa = |e: &Entry| resume_command_with(e, None, None, false, None, true, true).unwrap().unwrap();
        assert_eq!(run(&oc(None), None), "opencode --session 'abc-1'");
        assert_eq!(run(&oc(Some("plan")), None), "opencode --session 'abc-1' --agent plan");
        assert_eq!(run(&oc(Some("bypass")), Some("/o/bin/opencode")), "'/o/bin/opencode' --session 'abc-1' --auto");
        assert_eq!(
            run(&oc(Some("acceptEdits")), None),
            "env OPENCODE_PERMISSION='{\"edit\":\"allow\",\"bash\":\"ask\"}' OPENCODE_CONFIG_CONTENT='{\"permission\":{\"edit\":\"allow\",\"bash\":\"ask\"}}' opencode --session 'abc-1'"
        );
        assert_eq!(
            run(&oc(Some("ask")), None),
            "env OPENCODE_PERMISSION='{\"edit\":\"ask\",\"bash\":\"ask\"}' OPENCODE_CONFIG_CONTENT='{\"permission\":{\"edit\":\"ask\",\"bash\":\"ask\"}}' opencode --session 'abc-1'"
        );
        assert_eq!(run_sa(&oc(None)), "opencode --session 'abc-1' --standalone");
        assert_eq!(run_sa(&oc(Some("bypass"))), "opencode --session 'abc-1' --standalone --auto");
        let mut planted = oc(None);
        planted.agent_session_id = Some("--auto".into());
        planted.resume_argv = Some(vec!["opencode".into(), "--session".into(), "--auto".into()]);
        assert!(resume_command_with(&planted, None, None, false, None, false, true).is_err(), "an id that looks like an option never reaches the line");
        assert!(resume_command_with(&entry(Kind::Opencode, None, Some(&["opencode", "--auto", "--session", "abc-1"])), None, None, false, None, false, true).is_err(), "only the allow-listed shape");
        assert_eq!(resume_command(&entry(Kind::Shell, None, None), None, true).unwrap(), None);
        assert_eq!(resume_command(&entry(Kind::Claude, None, None), None, true).unwrap(), None, "no resume facts: a shell");
        // A registry edited on disk is checked again before anything runs.
        let evil = entry(Kind::Claude, None, Some(&["claude", "--resume", "abc-1; rm -rf ~"]));
        assert!(resume_command(&evil, None, true).is_err());
        let shell = entry(Kind::Claude, None, Some(&["sh", "-c", "id"]));
        assert!(resume_command(&shell, None, true).is_err());
        // An id planted as an option never reaches the command line, for either agent.
        for (kind, id, argv) in [
            (Kind::Claude, "--dangerously-skip-permissions", vec!["claude", "--resume", "--dangerously-skip-permissions"]),
            (Kind::Codex, "--yolo", vec!["codex", "resume", "--yolo"]),
            (Kind::Codex, "--dangerously-bypass-approvals-and-sandbox", vec!["codex", "resume", "--dangerously-bypass-approvals-and-sandbox"]),
        ] {
            let mut e = entry(kind, None, Some(&argv));
            e.agent_session_id = Some(id.into());
            assert!(resume_command(&e, None, true).is_err(), "{id}");
        }
        // Allow-listed facts that sessions.annotate did not sign (planted in the file) never resume the agent.
        assert!(resume_command(&b, None, false).is_err(), "bypass facts without a MAC");
        assert!(resume_command(&x, None, false).is_err());
        assert_eq!(resume_command(&entry(Kind::Shell, None, None), None, false).unwrap(), None, "a shell needs no MAC");
    }

    #[test]
    fn restore_launch_argv_mirrors_the_app() {
        let a = launch_argv("/bin/zsh", "'claude' '--resume' 'x'");
        assert_eq!(a[..4], ["/bin/zsh", "-l", "-i", "-c"]);
        assert_eq!(a[4], "'claude' '--resume' 'x'; exec \"${SHELL:-/bin/sh}\" -l");
        let f = launch_argv("/opt/homebrew/bin/fish", "'claude' '--resume' 'x'");
        assert!(f[4].starts_with("exec /bin/sh -c '"), "{}", f[4]);
        assert_eq!(quote("it's"), r"'it'\''s'");
    }
}
