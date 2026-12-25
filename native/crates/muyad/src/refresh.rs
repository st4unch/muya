//! Brings the agent of an open tab to the installed version: end it, then resume the same conversation in the same terminal
//! (docs/prd-session-refresh.md).
use crate::Muyad;
use crate::registry::{Annotate, Entry, Kind, State};
use muya_core::cli_version::{self, Proc, Update};
use muya_core::screen::ScreenMode;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long an agent may take to end after it was asked to.
const ENDS_WITHIN: Duration = Duration::from_secs(10);
const PROMPT_WITHIN: Duration = Duration::from_secs(5);
const STARTS_WITHIN: Duration = Duration::from_secs(20);
/// "When idle": how often to look, and how long it must have been at rest.
const LOOK_EVERY: Duration = Duration::from_secs(4);
const AT_REST: Duration = Duration::from_secs(8);
/// So many waiting tabs restart at the same time.
const AT_ONCE: usize = 3;

enum Job {
    /// Since when it is at rest, why it does not start yet, and whether it starts only at rest.
    Waiting(Option<Instant>, String, bool),
    /// The terminal that takes no input meanwhile.
    Working(u64),
    Failed(String),
}

#[derive(Default)]
pub struct Refresh {
    jobs: Mutex<HashMap<String, Job>>,
    watching: std::sync::atomic::AtomicBool,
    /// Runs between the first look at a job and what `refresh_status` or `refresh_look` makes of it.
    #[cfg(test)]
    meanwhile: Mutex<Option<Box<dyn Fn(&Refresh) + Send>>>,
}

struct Tab {
    id: u64,
    shell: i32,
    entry: Entry,
    agent: Proc,
    program: String,
}

fn name(k: Kind) -> &'static str {
    match k {
        Kind::Claude => "claude",
        Kind::Codex => "codex",
        Kind::Opencode => "opencode",
        Kind::Shell => "",
    }
}

fn until(limit: Duration, mut ok: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    while !ok() {
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

impl Refresh {
    fn jobs(&self) -> std::sync::MutexGuard<'_, HashMap<String, Job>> {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(test)]
    pub fn hold(&self, id: u64) {
        self.jobs().insert("test".into(), Job::Working(id));
    }

    #[cfg(test)]
    fn meanwhile(&self) {
        if let Some(f) = self.meanwhile.lock().unwrap().as_ref() {
            f(self);
        }
    }

    /// Ends a wait: with a failure, or without a trace. A restart that began since the caller looked is left alone, or its
    /// terminal would take input while only the shell is there.
    fn end_wait(&self, uuid: &str, failed: Option<String>) -> bool {
        let mut jobs = self.jobs();
        let waits = matches!(jobs.get(uuid), Some(Job::Waiting(..)));
        match failed {
            Some(why) if waits => drop(jobs.insert(uuid.into(), Job::Failed(why))),
            None if waits => drop(jobs.remove(uuid)),
            _ => {}
        }
        waits
    }

    /// Typed text would reach the shell instead of the agent.
    pub fn holds(&self, id: u64) -> bool {
        self.jobs().values().any(|j| matches!(j, Job::Working(i) if *i == id))
    }
}

/// The text between the two lines around Claude's input. `None`: not found.
fn input_box(lines: &[String]) -> Option<String> {
    let rule = |l: &String| l.trim().chars().count() > 10 && l.trim().chars().take(10).all(|c| c == '─');
    let end = lines.iter().rposition(rule)?;
    let start = lines[..end].iter().rposition(rule)?;
    let text = lines[start + 1..end].iter().map(|l| l.trim()).collect::<Vec<_>>().join("\n");
    text.strip_prefix('❯').map(|t| t.trim().to_string())
}

/// Why Claude must not be restarted now; `None` when it is at rest.
fn busy_with(lines: &[String], status: Option<&str>) -> Option<&'static str> {
    let s = muya_core::screen::parse_claude_screen(lines);
    if s.permission.is_some() {
        return Some("Claude is asking something.");
    }
    if s.background.is_some() || s.subagents.is_some_and(|n| n > 0) || muya_core::screen::agents_hidden_but_managed(lines) {
        return Some("Something runs in the background.");
    }
    if s.busy == Some(true) || s.activity.is_some() || status != Some("idle") {
        return Some("Claude is working.");
    }
    match input_box(lines).as_deref() {
        Some("") => None,
        Some(_) => Some("There is text in the input box."),
        None => Some("The input box is not visible."),
    }
}

impl Muyad {
    /// A message for the agent must not reach the bare shell.
    pub(crate) fn not_refreshing(&self, id: u64) -> Result<(), String> {
        if self.refresh.holds(id) { Err("the agent in that tab is being restarted; try again in a few seconds".into()) } else { Ok(()) }
    }

    fn refresh_tab(&self, uuid: &str) -> Result<Tab, String> {
        let entry = self.registry().and_then(|r| r.get(uuid)).filter(|e| e.state == State::Live).ok_or("That tab is not open.")?;
        self.refresh_tab_of(entry)
    }

    fn refresh_tab_of(&self, entry: Entry) -> Result<Tab, String> {
        let kind = name(entry.kind);
        let info = self.sessions().into_iter().find(|s| s.exited.is_none() && s.uuid.as_deref() == Some(&entry.uuid)).ok_or("That tab is not open.")?;
        if kind.is_empty() || entry.resume_argv.is_none() {
            return Err("Muya does not know the conversation of this tab.".into());
        }
        if !crate::restore::facts_authentic(self.scrollback_hub().as_deref(), &entry) {
            return Err("What Muya stored about this tab cannot be verified.".into());
        }
        let agent = cli_version::agent_in(info.pid, kind).ok_or("The agent does not run in this tab any more.")?;
        let program = match entry.kind {
            Kind::Codex => muya_core::codex::usable().map(str::to_owned),
            Kind::Opencode => muya_core::opencode::opencode_usable(),
            _ => muya_core::agents::claude_usable(),
        };
        Ok(Tab { id: info.id, shell: info.pid, agent, program: program.filter(|p| p.starts_with('/')).ok_or("The installed program was not found.")?, entry })
    }

    /// `refresh.status`
    pub fn refresh_status(&self) -> Value {
        let entries = self.registry().map(|r| r.entries()).unwrap_or_default();
        // A restart ends its own job.
        self.refresh.jobs().retain(|u, j| matches!(j, Job::Working(_)) || entries.iter().any(|e| e.uuid == *u));
        let rows: Vec<Value> = entries.into_iter().filter(|e| e.state == State::Live && e.kind != Kind::Shell).filter_map(|e| {
            let (uuid, kind) = (e.uuid.clone(), e.kind);
            let tab = self.refresh_tab_of(e).ok();
            let new = tab.as_ref().and_then(|t| cli_version::update(name(kind), &t.agent, t.program.as_ref()));
            #[cfg(test)]
            self.refresh.meanwhile();
            if new.is_none() {
                // Someone restarted it by hand.
                self.refresh.end_wait(&uuid, None);
            }
            let (state, note) = match self.refresh.jobs().get(&uuid) {
                None => ("ready", String::new()),
                Some(Job::Waiting(_, n, _)) => ("waiting", n.clone()),
                Some(Job::Working(_)) => ("working", String::new()),
                Some(Job::Failed(n)) => ("failed", n.clone()),
            };
            if new.is_none() && state == "ready" {
                return None;
            }
            let u = new.unwrap_or(Update { from: String::new(), to: String::new(), tools_only: false });
            let lost = tab.map(|t| cli_version::kept_options(name(kind), &t.agent.argv).1).unwrap_or_default();
            Some(json!({"uuid": uuid, "kind": name(kind), "from": u.from, "to": u.to, "reason": if u.tools_only { "tools" } else { "cli" }, "lost": lost, "state": state, "note": note, "canWait": kind == Kind::Claude}))
        }).collect();
        json!({"tabs": rows})
    }

    fn refresh_set(&self, uuid: &str, job: Option<Job>) {
        match job {
            Some(j) => self.refresh.jobs().insert(uuid.into(), j),
            None => self.refresh.jobs().remove(uuid),
        };
        let _ = self.emit_event("refresh-changed", &Value::Null);
    }

    /// `refresh.now`
    pub fn refresh_now(self: &Arc<Self>, uuid: &str, when_idle: bool) -> Result<Value, String> {
        let tab = self.refresh_tab(uuid)?;
        if when_idle && tab.entry.kind != Kind::Claude {
            return Err("Only Claude tells Muya reliably that it is idle.".into());
        }
        {
            let mut jobs = self.refresh.jobs();
            if matches!(jobs.get(uuid), Some(Job::Working(_))) {
                return Err("This tab is being restarted already.".into());
            }
            jobs.insert(uuid.into(), if when_idle { Job::Waiting(None, String::new(), true) } else { Job::Working(tab.id) });
        }
        let _ = self.emit_event("refresh-changed", &Value::Null);
        if when_idle {
            self.refresh_watch();
        } else {
            let (me, uuid) = (self.clone(), uuid.to_owned());
            std::thread::spawn(move || me.refresh_run(&uuid, tab));
        }
        Ok(json!({"ok": true}))
    }

    /// `refresh.all`: every tab that has something to do, a few at a time. Without `now` only Claude tabs, each when it is idle.
    pub fn refresh_all(self: &Arc<Self>, now: bool) -> Result<Value, String> {
        let rows = self.refresh_status()["tabs"].as_array().cloned().unwrap_or_default();
        let mut n = 0;
        {
            let mut jobs = self.refresh.jobs();
            for r in rows.iter().filter(|r| now || r["canWait"] == true) {
                let Some(u) = r["uuid"].as_str() else { continue };
                if matches!(jobs.get(u), None | Some(Job::Waiting(..))) {
                    jobs.insert(u.into(), Job::Waiting(None, String::new(), !now));
                    n += 1;
                }
            }
        }
        let _ = self.emit_event("refresh-changed", &Value::Null);
        self.refresh_watch();
        Ok(json!({"ok": true, "count": n}))
    }

    /// `refresh.cancel` without a tab: none waits any more.
    pub fn refresh_cancel_all(&self) -> Result<Value, String> {
        self.refresh.jobs().retain(|_, j| !matches!(j, Job::Waiting(..)));
        let _ = self.emit_event("refresh-changed", &Value::Null);
        Ok(json!({"ok": true}))
    }

    /// `refresh.cancel`
    pub fn refresh_cancel(&self, uuid: &str) -> Result<Value, String> {
        {
            let mut jobs = self.refresh.jobs();
            if matches!(jobs.get(uuid), Some(Job::Working(_))) {
                return Err("It is being restarted already.".into());
            }
            jobs.remove(uuid);
        }
        let _ = self.emit_event("refresh-changed", &Value::Null);
        Ok(json!({"ok": true}))
    }

    fn refresh_run(&self, uuid: &str, tab: Tab) {
        let end = self.refresh_steps(tab).err();
        if let Some(e) = &end {
            eprintln!("muyad: refresh: {uuid}: {e}");
        }
        self.refresh_set(uuid, end.map(Job::Failed));
    }

    fn refresh_steps(&self, tab: Tab) -> Result<(), String> {
        // Built first: whatever is wrong with it, the agent still runs.
        let command = self.refresh_command(&tab)?;
        if self.upgrade_status()["handoff_in_progress"] != Value::Null {
            return Err("Muya is updating its terminal service. Try again in a moment.".into());
        }
        if cli_version::proc(tab.agent.pid).is_none_or(|p| p.started != tab.agent.started) {
            return Err("The agent in this tab changed meanwhile. Try again.".into());
        }
        unsafe { libc::kill(tab.agent.pid, libc::SIGTERM) };
        if !until(ENDS_WITHIN, || cli_version::proc(tab.agent.pid).is_none_or(|p| p.started != tab.agent.started) && cli_version::shell_is_free(tab.shell)) {
            return Err("The agent did not end, so nothing was changed. End it yourself, then resume it from the Sessions page.".into());
        }
        // The line editor of a shell at its prompt switches echo off. One without a line editor takes the text as well.
        until(PROMPT_WITHIN, || muya_core::pty_state::echo_enabled(tab.shell) == Some(false));
        self.type_text(tab.id, &command, true, false)?;
        let kind = name(tab.entry.kind);
        if !until(STARTS_WITHIN, || cli_version::agent_in(tab.shell, kind).is_some_and(|p| p.pid != tab.agent.pid)) {
            return Err("It ended but did not start again. The tab is at its shell; what was typed is there.".into());
        }
        Ok(())
    }

    fn refresh_command(&self, tab: &Tab) -> Result<String, String> {
        let mut e = tab.entry.clone();
        if e.kind == Kind::Claude {
            let s = muya_core::screen::parse_claude_screen(&self.screen_lines(tab.id).unwrap_or_default());
            // What the person switched to in the tab, but only if it allows less than the signed facts: a screen can be made to say anything.
            let order = ["plan", "manual", "acceptEdits", "auto", "bypass"];
            let rank = |m: &str| order.iter().position(|o| *o == m);
            let mode = match s.mode {
                ScreenMode::Plan => Some("plan"),
                ScreenMode::AcceptEdits => Some("acceptEdits"),
                ScreenMode::Auto => Some("auto"),
                _ => None,
            };
            let less = mode.filter(|m| rank(m) < e.permission_mode.as_deref().map_or(Some(1), rank));
            if let (true, Some(m), Some(id)) = (s.mode_detected, less, e.agent_session_id.clone()) {
                e.permission_mode = Some(m.into());
                e.resume_argv = Some(["claude", "--resume", &id, "--permission-mode", m].map(String::from).to_vec());
                crate::registry::validate(&Annotate { uuid: e.uuid.clone(), kind: e.kind, agent_session_id: e.agent_session_id.clone(), permission_mode: e.permission_mode.clone(), resume_argv: e.resume_argv.clone() })?;
            }
        }
        let p = Some(tab.program.as_str());
        let base = crate::restore::resume_command_with(&e, p, p, e.kind == Kind::Codex && muya_core::codex::no_daemon(), p, e.kind == Kind::Opencode && muya_core::opencode::opencode_standalone(), true)?.ok_or("Muya does not know the conversation of this tab.")?;
        let kept = cli_version::kept_options(name(e.kind), &tab.agent.argv).0;
        Ok(kept.iter().fold(base, |c, o| format!("{c} {}", crate::restore::quote(o))))
    }

    fn refresh_watch(self: &Arc<Self>) {
        use std::sync::atomic::Ordering::SeqCst;
        if self.refresh.watching.swap(true, SeqCst) {
            return;
        }
        let me = Arc::downgrade(self);
        std::thread::spawn(move || {
            while let Some(m) = me.upgrade() {
                let waiting: Vec<String> = m.refresh.jobs().iter().filter(|(_, j)| matches!(j, Job::Waiting(..))).map(|(u, _)| u.clone()).collect();
                if waiting.is_empty() {
                    m.refresh.watching.store(false, SeqCst);
                    // One may have come just now.
                    if !m.refresh.jobs().values().any(|j| matches!(j, Job::Waiting(..))) || m.refresh.watching.swap(true, SeqCst) {
                        return;
                    }
                    continue;
                }
                let status = muya_core::agents::claude_statuses();
                waiting.iter().for_each(|u| m.refresh_look(u, &status));
                drop(m);
                std::thread::sleep(LOOK_EVERY);
            }
        });
    }

    fn refresh_look(self: &Arc<Self>, uuid: &str, status: &HashMap<i32, String>) {
        let tab = match self.refresh_tab(uuid) {
            Ok(t) => t,
            Err(e) => {
                #[cfg(test)]
                self.refresh.meanwhile();
                if self.refresh.end_wait(uuid, Some(e)) {
                    let _ = self.emit_event("refresh-changed", &Value::Null);
                }
                return;
            }
        };
        let busy = || busy_with(&self.screen_lines(tab.id).unwrap_or_default(), status.get(&tab.agent.pid).map(String::as_str));
        let start = {
            let mut jobs = self.refresh.jobs();
            let full = jobs.values().filter(|j| matches!(j, Job::Working(_))).count() >= AT_ONCE;
            let Some(Job::Waiting(since, note, at_rest)) = jobs.get_mut(uuid) else { return };
            let why = if *at_rest { busy() } else { None };
            let rested = why.is_none().then(|| since.unwrap_or_else(Instant::now));
            let ready = rested.is_some_and(|s| !*at_rest || s.elapsed() >= AT_REST);
            let why = why.or((ready && full).then_some("Waiting for its turn."));
            let news = note != why.unwrap_or_default();
            *note = why.unwrap_or_default().into();
            *since = rested;
            let start = ready && !full;
            if start {
                jobs.insert(uuid.into(), Job::Working(tab.id));
            }
            if !start && !news {
                return;
            }
            start
        };
        let _ = self.emit_event("refresh-changed", &Value::Null);
        if start {
            let (me, uuid) = (self.clone(), uuid.to_owned());
            std::thread::spawn(move || me.refresh_run(&uuid, tab));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAB: &str = "11111111-2222-4333-8444-555555555555";

    /// A daemon with one open tab whose agent is gone, so that nothing is left to restart in it.
    fn with_a_tab(dir: &std::path::Path) -> Arc<Muyad> {
        let m = Muyad::offline(std::path::Path::new("/nonexistent"), "0.1.0+0.0.0");
        m.set_state_dir(dir);
        let r = m.registry().unwrap();
        r.on_spawn(TAB, 7, 1, "/");
        r.annotate(&Annotate { uuid: TAB.into(), kind: Kind::Codex, agent_session_id: None, permission_mode: None, resume_argv: None }, |_| None).unwrap();
        m
    }

    /// While a restart runs, the terminal takes no input: whoever looked before it began must not take the job away.
    #[test]
    fn a_restart_that_begins_while_its_wait_is_ended_keeps_the_terminal_held() {
        let d = tempfile::tempdir().unwrap();
        let m = with_a_tab(d.path());
        let wait = || drop(m.refresh.jobs().insert(TAB.into(), Job::Waiting(None, String::new(), false)));
        // Without the restart both end the wait.
        wait();
        assert_eq!(m.refresh_status()["tabs"], json!([]));
        assert!(m.refresh.jobs().is_empty());
        wait();
        m.refresh_look(TAB, &HashMap::new());
        assert!(matches!(m.refresh.jobs().get(TAB), Some(Job::Failed(_))));
        // As `refresh_look` of the watching thread, or `refresh_now`, begins one.
        *m.refresh.meanwhile.lock().unwrap() = Some(Box::new(|r| drop(r.jobs().insert(TAB.into(), Job::Working(7)))));
        wait();
        assert_eq!(m.refresh_status()["tabs"][0]["state"], "working");
        assert!(m.not_refreshing(7).is_err(), "status");
        wait();
        m.refresh_look(TAB, &HashMap::new());
        assert!(m.not_refreshing(7).is_err(), "look");
        *m.refresh.meanwhile.lock().unwrap() = None;
        m.registry().unwrap().remove(TAB);
        m.refresh_status();
        assert!(m.not_refreshing(7).is_err(), "a tab that is gone from the list");
    }

    #[test]
    fn a_wait_that_was_cancelled_does_not_come_back_as_a_failure() {
        let d = tempfile::tempdir().unwrap();
        let m = with_a_tab(d.path());
        *m.refresh.meanwhile.lock().unwrap() = Some(Box::new(|r| r.jobs().clear()));
        m.refresh.jobs().insert(TAB.into(), Job::Waiting(None, String::new(), false));
        m.refresh_look(TAB, &HashMap::new());
        assert!(m.refresh.jobs().is_empty());
    }

    /// Two threads, because a cancel has no place of its own between its look and its removal.
    #[test]
    fn a_cancel_never_removes_a_restart() {
        let m = Muyad::offline(std::path::Path::new("/nonexistent"), "0.1.0+0.0.0");
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancels = std::thread::spawn({
            let (m, done) = (m.clone(), done.clone());
            move || while !done.load(std::sync::atomic::Ordering::SeqCst) { let _ = m.refresh_cancel(TAB); }
        });
        let lost = (0..200_000).filter(|_| {
            m.refresh.jobs().insert(TAB.into(), Job::Working(7));
            std::hint::spin_loop();
            // The end of the restart, as `refresh_run` writes it.
            m.refresh.jobs().remove(TAB).is_none()
        }).count();
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        cancels.join().unwrap();
        assert_eq!(lost, 0);
    }

    #[test]
    fn claude_is_at_rest_only_when_every_sign_says_so() {
        let screen = |input: &str, foot: &str| -> Vec<String> { ["● done", "", &"─".repeat(40), input, &"─".repeat(40), foot].map(String::from).to_vec() };
        let calm = screen("❯ ", "  ⏵⏵ auto mode on (shift+tab to cycle)");
        assert_eq!(busy_with(&calm, Some("idle")), None);
        for (lines, status) in [
            (calm.clone(), None),
            (calm.clone(), Some("busy")),
            (calm.clone(), Some("something new")),
            (screen("❯ half a sentence", ""), Some("idle")),
            (screen("text of a dialog", ""), Some("idle")),
            (vec!["❯ ".to_string()], Some("idle")),
            (screen("❯ ", "  ⏵⏵ auto mode on · 1 shell · ↓ to manage"), Some("idle")),
        ] {
            assert!(busy_with(&lines, status).is_some(), "{lines:?} {status:?}");
        }
        let two = ["─".repeat(40), "❯ ".into(), "  second line".into(), "─".repeat(40)];
        assert_eq!(busy_with(&two, Some("idle")), Some("There is text in the input box."));
    }
}
