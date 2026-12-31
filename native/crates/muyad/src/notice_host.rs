//! Tells the session that started a background agent or a crew run how it ended (docs/prd-background-agent-notify.md): through
//! Claude's channel, or as one line typed into its tab once that is ready. The answer of its next tool call is the third way (`broker_host`).
//! The records of the agents are the queue; what is here is only when to look, and one careful way to type.

use crate::actor::Cmd;
use crate::prompt_watch::{HelperNotifier, Notifier};
use crate::ready::{self, Look};
use crate::{Muyad, Phase};
use muya_core::background::crew_run::Crews;
use muya_core::background::manager::{now_ms, Manager, Who};
use muya_core::background::notice::{ancestors, clean, decision, line, Reason, short, Attached, Change, Key, Decisions, Kind, Notice, OwnerTab};
use muya_core::cli_version;
use muya_proto::SessionInfo;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// A screen that changes all the time is looked at this often.
const SETTLE: Duration = Duration::from_millis(150);
/// opencode shows a longer paste as a short stand-in, and then the line cannot be checked.
const OPENCODE_PASTE: usize = 120;
/// Seconds until the state of a tab is surely about the program that runs there now.
const STATE_SETTLED: u64 = 5;
/// So often in an hour the operator is told; what is late meanwhile comes in one text.
const TOLD_PER_HOUR: usize = 4;
/// `notices.log` starts again above this, and one older file is kept.
const LOG_SIZE: u64 = 256 * 1024;
/// So often a tab is looked at while a name waits for its Claude.
const NAME_EVERY: Duration = Duration::from_secs(1);
/// The box is looked at again after so many Backspaces.
const BACK: usize = 8;

/// As `Look::holds` says it.
const DRAFT: &str = "text in the box";
const KEEPS: &str = "text in the box that did not go aside";

#[derive(Debug, Clone, Copy)]
pub struct Times {
    /// Nothing is typed for this long after a key of the operator.
    pub quiet: Duration,
    /// Between two typed lines for one owner.
    pub gap: Duration,
    /// A held notice is looked at again, also when nothing moved.
    pub look: Duration,
    /// How long an answer that carried a notice has to make the owner read the state.
    pub grace: Duration,
    /// Until the operator hears of it.
    pub operator: Duration,
    /// The operator hears again of a notice that still waits.
    pub again: Duration,
    /// A draft in Claude's box without a key for so long was left there, and goes aside for the line.
    pub draft: Duration,
    pub confirm: Duration,
}

impl Times {
    pub fn standard() -> Self {
        let s = Duration::from_secs;
        #[allow(unused_mut)]
        let mut t = Self { quiet: s(2), gap: s(30), look: s(30), grace: s(60), operator: s(600), again: s(7200), draft: s(120), confirm: s(2) };
        #[cfg(feature = "test-hooks")]
        for (name, v) in [("QUIET", &mut t.quiet), ("GAP", &mut t.gap), ("LOOK", &mut t.look), ("GRACE", &mut t.grace), ("OPERATOR", &mut t.operator), ("AGAIN", &mut t.again), ("DRAFT", &mut t.draft), ("CONFIRM", &mut t.confirm)] {
            if let Some(ms) = std::env::var(format!("MUYA_TEST_NOTICE_{name}_MS")).ok().and_then(|m| m.parse().ok()) {
                *v = Duration::from_millis(ms);
            }
        }
        t
    }
}

/// What came from the operator's keys. No byte of it is kept.
#[derive(Debug, Clone, Copy)]
struct Keys {
    last: Instant,
    count: u64,
    enters: u64,
}

/// Per tab: when a key came last, and who types there right now.
pub struct Tabs {
    since: Instant,
    keys: Mutex<HashMap<u64, Keys>>,
    typing: Arc<(Mutex<HashSet<u64>>, Condvar)>,
    hub: OnceLock<Arc<Hub>>,
    /// The names that wait to be given to the Claude of a tab.
    names: Mutex<HashMap<u64, String>>,
}

impl Default for Tabs {
    fn default() -> Self {
        Self { since: Instant::now(), keys: Mutex::default(), typing: Arc::default(), hub: OnceLock::new(), names: Mutex::default() }
    }
}

/// Only one of Muya's own writers types into a tab at a time. The operator's keys never wait for it.
pub(crate) struct Typing(Arc<(Mutex<HashSet<u64>>, Condvar)>, u64);

impl Drop for Typing {
    fn drop(&mut self) {
        lock(&self.0.0).remove(&self.1);
        self.0.1.notify_all();
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Tabs {
    pub(crate) fn typing(&self, id: u64) -> Typing {
        let mut g = lock(&self.typing.0);
        while !g.insert(id) {
            g = self.typing.1.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        Typing(self.typing.clone(), id)
    }

    /// Something was typed that Muya did not submit. The flag of AC-5 is this time: it is over once the box is seen empty `quiet` later.
    pub(crate) fn key(&self, id: u64, enter: bool) {
        {
            let mut keys = lock(&self.keys);
            let k = keys.entry(id).or_insert(Keys { last: self.since, count: 0, enters: 0 });
            (k.last, k.count, k.enters) = (Instant::now(), k.count + 1, k.enters + u64::from(enter));
        }
        self.screen(id);
    }

    fn keys(&self, id: u64) -> Keys {
        // Before the first key it is as if one came when muyad started: what stood in the box then is not known.
        lock(&self.keys).get(&id).copied().unwrap_or(Keys { last: self.since, count: 0, enters: 0 })
    }

    /// Runs `send` unless a key came after the `count`th. A key that comes meanwhile waits, so it goes to the terminal after what was sent.
    fn unless_a_key(&self, id: u64, count: u64, send: impl FnOnce() -> bool) -> Option<bool> {
        let keys = lock(&self.keys);
        (keys.get(&id).map_or(0, |k| k.count) == count).then(send)
    }

    pub(crate) fn forget(&self, id: u64) {
        lock(&self.keys).remove(&id);
    }

    /// The screen of a tab changed. Called for every piece of output, so it does nothing unless a notice waits for that tab.
    pub(crate) fn screen(&self, id: u64) {
        if let Some(h) = self.hub.get().filter(|h| h.holds.load(SeqCst)) {
            if lock(&h.waits).contains(&id) {
                h.ring();
            }
        }
    }
}

struct Hub {
    agents: Option<Arc<Manager>>,
    crews: Option<Arc<Crews>>,
    decisions: Decisions,
    times: Times,
    rung: (Mutex<bool>, Condvar),
    holds: AtomicBool,
    /// Tabs with a held notice, by session id.
    waits: Mutex<HashSet<u64>>,
    state: Mutex<HashMap<String, Tab>>,
    /// Notices in an answer that is being written.
    leaving: Mutex<HashSet<Key>>,
    /// The last line about each notice.
    logged: Mutex<HashMap<String, String>>,
    file: Option<PathBuf>,
    notifier: Mutex<Arc<dyn Notifier>>,
    /// When the operator was told in the last hour.
    told: Mutex<Vec<Instant>>,
}

/// By the tab's uuid.
#[derive(Default)]
struct Tab {
    typed: Option<Instant>,
    /// A thread types there now.
    works: bool,
    /// This Claude, after this many Enters, holds another conversation: asking again starts a process.
    other: Option<(i32, i64, u64)>,
    /// Not before this.
    again: Option<Instant>,
    /// This Claude did not put a draft aside when it was asked to.
    keeps: Option<(i32, i64)>,
}

enum Typed {
    /// Nothing of it was typed.
    Held(&'static str),
    Unconfirmed,
    Delivered,
}

enum End {
    Delivered,
    /// Through the channel after all, once Claude had said which conversation it shows.
    Pushed,
    Unconfirmed,
    /// Nothing of it was typed.
    Held(String),
    Other(OwnerTab),
}

impl Hub {
    fn ring(&self) {
        *lock(&self.rung.0) = true;
        self.rung.1.notify_all();
    }

    fn all(&self) -> Vec<Notice> {
        let mut n = self.agents.as_ref().map(|m| m.notices()).unwrap_or_default();
        n.extend(self.crews.as_ref().map(|c| c.notices()).unwrap_or_default());
        n.extend(self.decisions.notices());
        n
    }

    fn change(&self, k: &Key, c: Change) -> bool {
        match k.kind {
            Kind::Agent => self.agents.as_ref().is_some_and(|m| m.change_notice(&k.id, k.since_ms, c)),
            Kind::Crew => self.crews.as_ref().is_some_and(|m| m.change_notice(&k.id, k.since_ms, c)),
            Kind::Server | Kind::Provider | Kind::Task(_) => self.decisions.change(k, c),
        }
    }

    /// Marks all as sent, before anything goes out: after a crash they must not go out again. None is marked if one is gone.
    fn claim(&self, of: &[Notice]) -> bool {
        let ok = of.iter().all(|n| self.change(&n.key(), Change::Sent(true)));
        if !ok {
            self.release(of);
        }
        ok
    }

    fn release(&self, of: &[Notice]) {
        of.iter().for_each(|n| {
            self.change(&n.key(), Change::Sent(false));
        });
    }

    fn end(&self, of: &[Notice]) {
        of.iter().for_each(|n| {
            self.change(&n.key(), Change::Ended);
        });
    }

    /// Also into a file: the error output of the installed `muyad` goes nowhere.
    fn write(&self, line: &str) {
        eprintln!("muyad: notice: {line}");
        let Some(f) = &self.file else { return };
        if std::fs::metadata(f).is_ok_and(|m| m.len() > LOG_SIZE) {
            let _ = std::fs::rename(f, f.with_extension("log.1"));
        }
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(f) {
            let _ = std::io::Write::write_all(&mut f, format!("{} {line}\n", now_ms()).as_bytes());
        }
    }

    /// No name and no text of anyone. A notice that stays held for the same reason is written once.
    fn log(&self, of: &[Notice], tab: Option<u64>, what: &str) {
        let mut l = lock(&self.logged);
        for n in of {
            let to = format!("tab {}: {what}", tab.map_or("-".into(), |t| t.to_string()));
            if l.insert(n.id.clone(), to.clone()).as_ref() != Some(&to) {
                self.write(&format!("{} {}: {to}", n.kind.word(), n.id));
            }
        }
    }
}

/// The conversation, from what a program was started with and what its tab shows. The person can have gone on to another one: opencode's
/// state says which, and for Codex it is nobody's where the two differ.
fn which(program: &str, named: Option<String>, shown: Option<String>) -> String {
    match (named, shown) {
        (Some(n), Some(s)) if n != s && program != "opencode" => format!("{n} or {s}"),
        (n, s) => s.or(n).unwrap_or_default(),
    }
}

/// The listener of `session`'s live channel is the Claude `now`, or below it.
fn has_channel(session: &str, now: &OwnerTab) -> bool {
    now.program == "claude" && muya_core::broker::channel_pid(session).is_some_and(|p| ancestors(p).contains(&now.pid))
}

/// The Claude that `pid` runs below, as an owner outside of every tab, if it says which conversation it shows.
fn claude_above(pid: i32) -> Option<OwnerTab> {
    ancestors(pid).into_iter().filter_map(cli_version::proc).find_map(|p| {
        let conversation = muya_core::agents::claude_session_of(p.pid, p.started)?;
        Some(OwnerTab { tab: String::new(), program: "claude".into(), pid: p.pid, started: p.started, conversation })
    })
}

/// The operator gave Ctrl+S, or what it does, to something else in Claude.
fn stash_key_is_other() -> bool {
    std::fs::read_to_string(muya_core::schedules::claude_dir().join("keybindings.json")).is_ok_and(|k| k.to_lowercase().contains("ctrl+s") || k.contains("chat:stash"))
}

/// Time for a test to press a key exactly here. Says that it waits, and waits for `<file>.go`.
#[cfg(feature = "test-hooks")]
fn pause(at: &str) {
    let Some(f) = std::env::var_os("MUYA_TEST_NOTICE_PAUSE").map(|d| std::path::Path::new(&d).join(at)) else { return };
    if std::fs::rename(&f, f.with_extension("here")).is_ok() {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end && std::fs::remove_file(f.with_extension("go")).is_err() {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Muyad {
    /// Starts telling owners. Call once, after the sessions are known.
    pub fn start_notices(self: &Arc<Self>, agents: Option<Arc<Manager>>, crews: Option<Arc<Crews>>, times: Times) {
        let hub = Arc::new(Hub {
            agents,
            crews,
            decisions: Decisions::default(),
            times,
            rung: Default::default(),
            holds: AtomicBool::new(false),
            waits: Default::default(),
            state: Default::default(),
            leaving: Default::default(),
            logged: Default::default(),
            file: self.state_dir().map(|d| d.join("notices.log")),
            notifier: Mutex::new(Arc::new(HelperNotifier::detect())),
            told: Default::default(),
        });
        if self.notices.hub.set(hub.clone()).is_err() {
            return;
        }
        if let Some(m) = &hub.agents {
            let h = hub.clone();
            m.on_notice(move || h.ring());
        }
        if let Some(c) = &hub.crews {
            let h = hub.clone();
            c.on_notice(move || h.ring());
        }
        let h = Arc::downgrade(&hub);
        hub.decisions.on_notice(move || { h.upgrade().iter().for_each(|h| h.ring()) });
        let me = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("notices".into()).spawn(move || {
            loop {
                let Some(m) = me.upgrade() else { return };
                let next = m.look_at_notices(&hub);
                drop(m);
                let mut rung = lock(&hub.rung.0);
                let until = next.map(|d| Instant::now() + d);
                while !*rung {
                    let left = until.map(|u| u.saturating_duration_since(Instant::now()));
                    if left.is_some_and(|l| l.is_zero()) {
                        break;
                    }
                    // The upper bound only lets the thread end with its muyad.
                    let (g, _) = hub.rung.1.wait_timeout(rung, left.unwrap_or(Duration::from_secs(3600))).unwrap_or_else(|e| e.into_inner());
                    rung = g;
                }
                drop(rung);
                std::thread::sleep(SETTLE);
                *lock(&hub.rung.0) = false;
            }
        });
    }

    /// One look at everything that is due; returns when the next one is needed. Starts no process.
    fn look_at_notices(self: &Arc<Self>, hub: &Arc<Hub>) -> Option<Duration> {
        let all = hub.all();
        lock(&hub.logged).retain(|id, _| all.iter().any(|n| n.id == *id));
        if all.is_empty() {
            hub.holds.store(false, SeqCst);
            lock(&hub.waits).clear();
            lock(&hub.state).retain(|_, t| t.works || t.typed.is_some_and(|a| a.elapsed() < hub.times.gap));
            return None;
        }
        self.tell_operator(hub, &all);
        let now = now_ms();
        let mut next = hub.times.look;
        for n in all.iter().filter(|n| !n.due.told && !n.kind.is_decision()) {
            let left = hub.times.operator.saturating_sub(Duration::from_millis(now.saturating_sub(n.due.since_ms)));
            // None left: it waits for its turn.
            next = if left.is_zero() { next } else { next.min(left) };
        }
        let mut groups: Vec<Vec<Notice>> = Vec::new();
        for n in all {
            if n.due.sent {
                continue;
            }
            let wait = if n.reading { hub.times.quiet / 2 } else { hub.times.grace.saturating_sub(Duration::from_millis(now.saturating_sub(n.due.attached_ms))) };
            if n.reading || (n.due.attached_ms > 0 && !wait.is_zero()) {
                next = next.min(wait);
                continue;
            }
            match groups.iter_mut().find(|g| g[0].owner == n.owner && g[0].tab == n.tab) {
                Some(g) => g.push(n),
                None => groups.push(vec![n]),
            }
        }
        let sessions = self.sessions();
        let find = |g: &[Notice]| sessions.iter().find(|s| s.exited.is_none() && s.uuid.as_deref() == Some(&g[0].tab.tab));
        // Set before the looks: a change from now on rings again.
        *lock(&hub.waits) = groups.iter().filter_map(|g| find(g)).map(|s| s.id).collect();
        hub.holds.store(true, SeqCst);
        for g in groups {
            if g[0].tab.outside() {
                self.tell_outside(hub, &g);
                continue;
            }
            let Some(info) = find(&g) else {
                hub.log(&g, None, "held: the tab is closed");
                continue;
            };
            match self.tell_owner(hub, info, g) {
                Some(again) => next = next.min(again),
                None => {}
            }
        }
        Some(next.max(Duration::from_millis(20)))
    }

    /// Returns when to look again, if that is sooner than the fallback.
    fn tell_owner(self: &Arc<Self>, hub: &Arc<Hub>, info: &SessionInfo, of: Vec<Notice>) -> Option<Duration> {
        let owner = of[0].tab.clone();
        let Some(now) = self.owner_now(info, &owner) else {
            hub.log(&of, Some(info.id), "held: its program does not run there");
            return None;
        };
        // A Claude that does not say it is asked, before anything goes to it and when everything else fits.
        let unsure = owner.program == "claude" && now.conversation.is_empty();
        if !owner.is(&now) && !unsure {
            hub.log(&of, Some(info.id), "held: another conversation");
            return None;
        }
        if !unsure && self.told_by_channel(hub, info, &of, &now) {
            return None;
        }
        let keys = self.notices.keys(info.id);
        {
            let mut state = lock(&hub.state);
            let t = state.entry(owner.tab.clone()).or_default();
            if t.works {
                return None;
            }
            let at = t.typed.map(|a| a + hub.times.gap).max(t.again);
            if let Some(left) = at.map(|a| a.saturating_duration_since(Instant::now())).filter(|d| !d.is_zero()) {
                return Some(left);
            }
            if t.other == Some((now.pid, now.started, keys.enters)) {
                hub.log(&of, Some(info.id), "held: another conversation");
                return None;
            }
        }
        if !(unsure && has_channel(&of[0].owner, &now)) {
            let draft = Some(hub.times.draft).filter(|_| lock(&hub.state).get(&owner.tab).is_none_or(|t| t.keeps != Some((now.pid, now.started))));
            if let Err((why, again)) = self.may_type(hub.times.quiet, draft, info, &owner) {
                hub.log(&of, Some(info.id), &format!("held: {why} ({})", owner.program));
                return again;
            }
        }
        lock(&hub.state).entry(owner.tab.clone()).or_default().works = true;
        let (me, hub, info) = (self.clone(), hub.clone(), info.clone());
        std::thread::spawn(move || {
            let end = me.type_notice(&hub, &info, &owner, &of);
            let pushed = matches!(end, End::Pushed);
            {
                let mut state = lock(&hub.state);
                let t = state.entry(owner.tab.clone()).or_default();
                t.works = false;
                match &end {
                    End::Delivered | End::Unconfirmed => t.typed = Some(Instant::now()),
                    End::Other(o) => t.other = Some((o.pid, o.started, keys.enters)),
                    End::Held(w) if w == KEEPS => t.keeps = Some((now.pid, now.started)),
                    End::Held(_) | End::Pushed => {}
                }
                // Each try may start a process, so a Claude that is not listed, or that no file names, is not asked again at once.
                t.again = match &end {
                    End::Held(w) if unsure || w.contains("claude agents") => Some(Instant::now() + hub.times.look),
                    End::Held(_) => Some(Instant::now() + Duration::from_secs(1)),
                    _ => None,
                };
            }
            let what = match &end {
                End::Delivered => "typed: delivered".into(),
                End::Pushed => String::new(),
                End::Unconfirmed => "typed: unconfirmed".into(),
                End::Held(why) => format!("held: {why}"),
                End::Other(_) => "held: another conversation".into(),
            };
            if !pushed {
                hub.log(&of, Some(info.id), &what);
            }
            hub.ring();
        });
        None
    }

    /// The program of `owner` as it runs in its tab now. Reads the process table, starts nothing.
    fn owner_now(&self, info: &SessionInfo, owner: &OwnerTab) -> Option<OwnerTab> {
        let same = cli_version::proc(owner.pid).filter(|p| p.started == owner.started && cli_version::holds_terminal(info.pid, p.pid) && ancestors(p.pid).contains(&info.pid));
        let p = same.or_else(|| cli_version::agent_in(info.pid, &owner.program))?;
        let conversation = self.conversation_of(info.id, &owner.program, &p, (p.pid, p.started) == (owner.pid, owner.started));
        Some(OwnerTab { tab: info.uuid.clone().unwrap_or_default(), program: owner.program.clone(), pid: p.pid, started: p.started, conversation })
    }

    /// The conversation in a tab, as far as it is known without starting a process. For Codex and opencode: the state of a tab can still name the conversation of the program
    /// before this one, so it counts only for a `known` process, and once that has run for a while. Another process must name its own.
    fn conversation_of(&self, id: u64, program: &str, p: &cli_version::Proc, known: bool) -> String {
        let args: Vec<&str> = p.argv.iter().map(String::as_str).collect();
        let named = match program {
            "opencode" => muya_core::opencode::argv_session_id(args.get(1..).unwrap_or_default()),
            "codex" => args.iter().skip_while(|a| **a != "resume").find(|a| muya_core::codex::is_thread_id(a)).map(|a| a.to_string()),
            _ => return muya_core::agents::claude_session_of(p.pid, p.started).unwrap_or_default(),
        };
        if !known || now_ms() / 1000 < p.started as u64 + STATE_SETTLED {
            return named.unwrap_or_default();
        }
        let state = self.ask(id, |reply| Cmd::Screen { reply }).unwrap_or_default();
        let v: serde_json::Value = serde_json::from_str(&state).unwrap_or_default();
        let shown = v["agentSessionId"].as_str().filter(|_| v["agentKind"] == program).map(str::to_string);
        which(program, named, shown)
    }

    /// Claude's own channel, if the listener is the Claude of the owner's tab: the same conversation can be open in a second one.
    fn told_by_channel(&self, hub: &Hub, info: &SessionInfo, of: &[Notice], now: &OwnerTab) -> bool {
        if now.conversation.is_empty() || !has_channel(&of[0].owner, now) {
            return false;
        }
        self.push(hub, Some(info.id), of)
    }

    fn push(&self, hub: &Hub, tab: Option<u64>, of: &[Notice]) -> bool {
        if !hub.claim(of) {
            return false;
        }
        #[cfg(feature = "test-hooks")]
        let refused = std::env::var_os("MUYA_TEST_NOTICE_REFUSE").is_some_and(|f| std::path::Path::new(&f).exists());
        #[cfg(not(feature = "test-hooks"))]
        let refused = false;
        if !refused && muya_core::background::tell(&of[0].owner, of[0].kind.word(), &short(&of[0].name), &line(of)) {
            hub.end(of);
            hub.log(of, tab, "channel: delivered");
            return true;
        }
        hub.release(of);
        hub.log(of, tab, "channel: refused");
        false
    }

    /// AC-12: a Claude outside of Muya has its channel and nothing else. While that is away, or leads to another conversation, it is held.
    fn tell_outside(&self, hub: &Hub, of: &[Notice]) {
        match muya_core::broker::channel_pid(&of[0].owner).and_then(claude_above) {
            Some(now) if of[0].tab.is(&now) => {
                self.push(hub, None, of);
            }
            Some(_) => hub.log(of, None, "held: another conversation"),
            None => hub.log(of, None, "held: its channel is not there"),
        }
    }

    fn look(&self, id: u64, program: &str) -> Look {
        self.screen_cells(id).map(|(s, _)| ready::look(program, &s)).unwrap_or_default()
    }

    /// `Ok(true)`: once the draft in the box is put aside, which may be done when no key came for `draft`; `None` = never.
    /// `Err`: why not, and when it may change without anything moving.
    fn may_type(&self, quiet: Duration, draft: Option<Duration>, info: &SessionInfo, owner: &OwnerTab) -> Result<bool, (&'static str, Option<Duration>)> {
        if self.refresh.holds(info.id) {
            return Err(("the tab is being restarted", Some(Duration::from_secs(1))));
        }
        if self.phase() != Phase::Normal || self.input_is_held() {
            return Err(("the terminal service is being updated", Some(Duration::from_secs(1))));
        }
        let since = self.notices.keys(info.id).last.elapsed();
        let quiet = quiet.saturating_sub(since);
        if !quiet.is_zero() {
            return Err(("keys", Some(quiet)));
        }
        let look = self.look(info.id, &owner.program);
        match (look.holds(), draft) {
            (None, _) => Ok(false),
            // A second draft would take the place of the first.
            (Some(DRAFT), Some(after)) if owner.program == "claude" && !look.aside && !stash_key_is_other() => match after.saturating_sub(since) {
                left if left.is_zero() => Ok(true),
                left => Err((DRAFT, Some(left))),
            },
            (Some(why), _) => Err((why, None)),
        }
    }

    /// The bytes that paste `text`, if the program takes pastes as such: anything else would act on them key by key.
    fn paste_of(&self, id: u64, text: String) -> Option<Vec<u8>> {
        self.ask(id, |reply| Cmd::Paste { text, reply }).filter(|p| p.starts_with(b"\x1b[200~"))
    }

    fn type_notice(&self, hub: &Hub, info: &SessionInfo, owner: &OwnerTab, of: &[Notice]) -> End {
        let id = info.id;
        let held = |why: &str| End::Held(why.into());
        let Some(mut now) = self.owner_now(info, owner) else { return held("its program does not run there") };
        if owner.program == "claude" {
            // It can take seconds, in which others may type.
            let enters = self.notices.keys(id).enters;
            match muya_core::agents::claude_session_in(info.pid) {
                Ok(Some(s)) => now.conversation = s,
                Ok(None) => return held("not in the list of claude agents"),
                Err(_) => return held("claude agents did not answer"),
            }
            if self.notices.keys(id).enters != enters {
                return held("something changed");
            }
        }
        if !owner.is(&now) {
            return End::Other(now);
        }
        // Only a file that names no conversation leads here with a channel.
        if self.told_by_channel(hub, info, of, &now) {
            return End::Pushed;
        }
        let same = || self.owner_now(info, owner).is_some_and(|n| (n.pid, n.started) == (now.pid, now.started) && (n.conversation.is_empty() || n.conversation == now.conversation || owner.program != "claude"));
        let draft = Some(hub.times.draft).filter(|_| lock(&hub.state).get(&owner.tab).is_none_or(|t| t.keeps != Some((now.pid, now.started))));
        match self.type_when_ready(hub.times, draft, info, owner, &line(of), &same, &|| hub.claim(of), &|| hub.release(of)) {
            Typed::Held(why) => End::Held(why.into()),
            Typed::Unconfirmed => End::Unconfirmed,
            Typed::Delivered => {
                hub.end(of);
                End::Delivered
            }
        }
    }

    /// Types `text` into the empty box of `owner` and submits it, if nobody else types meanwhile. `same`: the program and its conversation are
    /// still the ones that are meant. `claim` is asked right before the first byte goes out, and `release` takes that back.
    #[allow(clippy::too_many_arguments)]
    fn type_when_ready(&self, times: Times, draft: Option<Duration>, info: &SessionInfo, owner: &OwnerTab, text: &str, same: &dyn Fn() -> bool, claim: &dyn Fn() -> bool, release: &dyn Fn()) -> Typed {
        let id = info.id;
        let held = Typed::Held;
        let _typing = self.notices.typing(id);
        // Everything is looked at again, and a key from here on is one that came in between.
        let count = self.notices.keys(id).count;
        let aside = match self.may_type(times.quiet, draft, info, owner) {
            Ok(aside) => aside,
            Err((why, _)) => return held(why),
        };
        #[cfg(feature = "test-hooks")]
        pause("PASTE");
        let undisturbed = || !self.refresh.holds(id) && self.phase() == Phase::Normal && same();
        let size = if owner.program == "opencode" { OPENCODE_PASTE } else { usize::MAX };
        let all: Vec<char> = text.chars().collect();
        let Some(parts) = all.chunks(size.min(all.len())).map(|part| self.paste_of(id, part.iter().collect())).collect::<Option<Vec<_>>>() else { return held("its program takes no paste") };
        let seen = |ok: &dyn Fn(&Look) -> bool| {
            let end = Instant::now() + times.confirm;
            loop {
                if ok(&self.look(id, &owner.program)) {
                    return true;
                }
                if Instant::now() >= end {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        let there = |l: &Look| !l.asks && !l.busy && l.holds_only(text);
        // Encoded before, so that nothing stands between the check for keys and the key.
        let with = |k: &str, mods: u16| self.ask(id, |reply| Cmd::Key { key: k.into(), mods, text: None, reply }).unwrap_or_default();
        let encoded = |k: &str| with(k, 0);
        let press = |b: &Vec<u8>| !b.is_empty() && self.notices.unless_a_key(id, count, || self.send_now(id, b.clone())) == Some(true);
        // Claude puts a draft aside and brings it back with the same key. Whoever types meanwhile finds "draft stashed" above the box, and
        // Claude itself brings the draft back after the next prompt.
        let stash = with("s", muya_proto::MOD_CTRL);
        let bring_back = || {
            let l = self.look(id, &owner.program);
            if aside && l.aside && l.holds().is_none() && same() {
                press(&stash);
            }
        };
        if !undisturbed() {
            return held("something changed");
        }
        if aside {
            if !press(&stash) {
                return held("keys");
            }
            if !seen(&|l| l.aside && l.holds().is_none()) {
                // Gone without a sign of it: the same key again.
                if self.look(id, &owner.program).holds().is_none() {
                    press(&stash);
                }
                return held(KEEPS);
            }
        }
        if !undisturbed() || !claim() {
            bring_back();
            return held("something changed");
        }
        for (i, part) in parts.into_iter().enumerate() {
            match self.notices.unless_a_key(id, count, || self.send_now(id, part)) {
                Some(true) => {}
                _ if i > 0 => return Typed::Unconfirmed,
                sent => {
                    release();
                    bring_back();
                    return held(if sent.is_none() { "keys" } else { "the terminal service is being updated" });
                }
            }
        }
        // A draft that comes back stands in the box right after the Enter.
        let kept = self.look(id, &owner.program).aside;
        if seen(&there) {
            for _ in 0..2 {
                // As in `type_text`: a fast Enter counts as part of the paste. The last look is after the pause.
                std::thread::sleep(Duration::from_millis(150));
                let enter = encoded("enter");
                if !undisturbed() || !there(&self.look(id, &owner.program)) {
                    break;
                }
                #[cfg(feature = "test-hooks")]
                pause("ENTER");
                if !press(&enter) {
                    break;
                }
                if seen(&|l| l.text.as_deref().is_some_and(|t| l.busy || t.is_empty() || (kept && !l.aside && ready::rest_of(text, t).is_none() && ready::rest_of(t, text).is_none()))) {
                    if aside && !seen(&|l| !l.aside) {
                        bring_back();
                    }
                    return Typed::Delivered;
                }
            }
        }
        // What is ours goes away again, a few characters at a time, and only while the box holds nothing else. After a key of anyone
        // nothing more is removed: a line that stays there is better than a lost draft.
        let left = |l: &Look| l.text.as_deref().filter(|_| !l.asks).and_then(|t| ready::rest_of(t, text));
        let back = encoded("backspace");
        let mut rest = left(&self.look(id, &owner.program)).filter(|n| *n > 0 && same());
        while let Some(before) = rest {
            if !(0..BACK).all(|_| press(&back)) {
                break;
            }
            rest = None;
            // Spaces are not counted, and a slow program may still be at it: one Backspace too many finds an empty box.
            if seen(&|l| left(l).is_some_and(|n| n < before)) {
                rest = left(&self.look(id, &owner.program)).filter(|n| *n > 0);
            }
            #[cfg(feature = "test-hooks")]
            pause("BACK");
        }
        bring_back();
        Typed::Unconfirmed
    }

    /// AC-20, AC-23: the mark is on disk before the notification.
    fn tell_operator(&self, hub: &Arc<Hub>, all: &[Notice]) {
        // The operator's own answer is no news to them.
        let late: Vec<&Notice> = all.iter().filter(|n| !n.kind.is_decision()).filter(|n| {
            let after = if n.due.told { hub.times.again } else { hub.times.operator };
            now_ms().saturating_sub(n.due.since_ms.max(n.due.told_ms)) >= after.as_millis() as u64
        }).collect();
        let mut told = lock(&hub.told);
        told.retain(|t| t.elapsed() < Duration::from_secs(3600));
        let free = TOLD_PER_HOUR - told.len().min(TOLD_PER_HOUR);
        if late.is_empty() || free == 0 {
            return;
        }
        // The last one of the hour is for everything that is late by then.
        let joined = late.len() >= free && late.len() > 1;
        let mut out = Vec::new();
        for n in &late {
            if !hub.change(&n.key(), Change::Told) {
                continue;
            }
            let info = self.sessions().into_iter().find(|s| s.uuid.as_deref() == Some(&n.tab.tab));
            let named = info.as_ref().and_then(|i| self.term_names.lock().unwrap().get(&i.id).cloned());
            let folder = info.as_ref().and_then(|i| std::path::Path::new(&i.cwd).file_name().map(|f| f.to_string_lossy().into_owned()));
            let tab = Some(n.owner_name.clone()).filter(|t| !t.trim().is_empty()).or(named).or(folder).unwrap_or_else(|| "its tab".into());
            let what = if n.kind == Kind::Crew { "Crew run of" } else { "Background agent" };
            hub.log(std::slice::from_ref(*n), info.as_ref().map(|i| i.id), "the operator was told");
            out.push((info.map_or(0, |i| i.id), format!("{what} \"{}\" stopped or needs you, and \"{}\" could not be told.", clean(&n.name), clean(&tab))));
        }
        if joined && out.len() > 1 {
            let names: Vec<String> = late.iter().take(3).map(|n| format!("\"{}\"", clean(&n.name))).collect();
            let more = if late.len() > 3 { format!(" and {} more", late.len() - 3) } else { String::new() };
            out = vec![(out[0].0, format!("{}{more} stopped or need you, and the sessions that started them could not be told.", names.join(", ")))];
        }
        told.extend(out.iter().map(|_| Instant::now()));
        if !out.is_empty() {
            // The helper may wait for the operator.
            let notifier = lock(&hub.notifier).clone();
            std::thread::spawn(move || out.iter().for_each(|(id, body)| notifier.notify(*id, "Muya", body)));
        }
    }

    // ---- For the broker: whose tab a caller is in, and the third way ----

    /// The tab and the agent program that `pid`, verified as `caller`, runs in.
    pub(crate) fn tab_of_caller(&self, pid: i32, caller: &str) -> Option<OwnerTab> {
        let chain = ancestors(pid);
        // In no tab. A listener below another Claude is not the channel of this one.
        let outside = || {
            let (me, listener) = (claude_above(pid)?, claude_above(muya_core::broker::channel_pid(caller)?)?);
            ((me.pid, me.started) == (listener.pid, listener.started)).then_some(me)
        };
        let Some(info) = self.sessions().into_iter().find(|s| s.exited.is_none() && chain.contains(&s.pid)) else { return outside() };
        // The child of the tab's shell that everything else hangs below, or the program itself where a tab has no shell.
        let at = chain.iter().position(|p| *p == info.pid)?;
        let program = if caller.starts_with("codex-tab-") { "codex" } else if caller.starts_with("opencode-tab-") { "opencode" } else { "claude" };
        let p = cli_version::proc(info.pid).filter(|p| at == 0 || cli_version::is_agent(p, program)).or_else(|| cli_version::proc(*chain.get(at.checked_sub(1)?)?));
        // The system tells nothing about a program of root, as `login` is.
        let Some(p) = p else { return outside() };
        let mut conversation = self.conversation_of(info.id, program, &p, true);
        if program == "claude" && conversation.is_empty() {
            conversation = caller.to_string();
        }
        Some(OwnerTab { tab: info.uuid?, program: program.into(), pid: p.pid, started: p.started, conversation })
    }

    /// The tab where `caller`, a session the broker knows, runs now. Tab numbers come again, so a program that started after `asked_ms`
    /// is not the one that asked.
    fn tab_of_session(&self, caller: &str, asked_ms: u64) -> Option<OwnerTab> {
        let numbered = ["codex", "opencode"].into_iter().find_map(|p| Some((p, caller.strip_prefix(p)?.strip_prefix("-tab-")?.to_string())));
        for info in self.sessions().into_iter().filter(|s| s.exited.is_none()) {
            let program = match &numbered {
                Some((p, id)) if *id == info.id.to_string() => *p,
                Some(_) => continue,
                None => "claude",
            };
            let Some(p) = cli_version::agent_in(info.pid, program) else { continue };
            let conversation = self.conversation_of(info.id, program, &p, true);
            let same = if numbered.is_some() { p.started as u64 <= asked_ms / 1000 + 1 } else { conversation == caller };
            if same {
                return Some(OwnerTab { tab: info.uuid?, program: program.into(), pid: p.pid, started: p.started, conversation });
            }
        }
        muya_core::broker::channel_pid(caller).and_then(claude_above).filter(|t| t.conversation == caller)
    }

    /// Tells the session that asked for a server or provider what the operator said. A session that is gone is not looked for.
    pub fn tell_decision(&self, kind: Kind, name: &str, caller: &str, asked_ms: u64, approved: bool) {
        self.tell_session(kind, name, caller, asked_ms, if approved { Reason::Approved } else { Reason::Rejected });
    }

    /// The same for work that ended after the call that began it.
    pub fn tell_session(&self, kind: Kind, name: &str, caller: &str, asked_ms: u64, reason: Reason) {
        let Some(hub) = self.notices.hub.get().filter(|_| !caller.is_empty()) else { return };
        if let Some(id) = caller.strip_prefix("background:") {
            // One that is closed is not started again for it.
            let open = |m: &&Arc<Manager>| m.view(Who::Operator, id).is_ok_and(|v| ["starting", "working", "waiting", "idle"].iter().any(|s| v["state"] == *s));
            if let Some(m) = hub.agents.as_ref().filter(open) {
                let _ = m.send(Who::Operator, id, &decision(kind, reason, name));
            }
        } else if let Some(tab) = self.tab_of_session(caller, asked_ms) {
            hub.decisions.add(kind, name, caller, tab, reason);
        }
    }

    /// Gives the Claude in tab `id` the name that the tab got: its own `/rename`, typed once its box is empty and it works on nothing. A name that
    /// is given meanwhile takes the place of the one that waits.
    pub fn name_claude(self: &Arc<Self>, id: u64, name: &str) -> Result<(), String> {
        let name = muya_core::history::checked_name(name)?.to_string();
        let info = self.sessions().into_iter().find(|s| s.id == id && s.exited.is_none()).ok_or("no such session")?;
        let p = cli_version::agent_in(info.pid, "claude").ok_or("no Claude runs in that tab")?;
        let conversation = muya_core::agents::claude_session_of(p.pid, p.started).ok_or("its conversation is not known")?;
        if lock(&self.notices.names).insert(id, name).is_some() {
            return Ok(());
        }
        let owner = OwnerTab { tab: info.uuid.clone().unwrap_or_default(), program: "claude".into(), pid: p.pid, started: p.started, conversation };
        let me = Arc::downgrade(self);
        std::thread::spawn(move || {
            let title = || muya_core::history::user_session_titles(std::slice::from_ref(&owner.conversation)).remove(&owner.conversation);
            let mut had = title();
            while let Some(m) = me.upgrade() {
                let same = || cli_version::proc(owner.pid).is_some_and(|p| p.started == owner.started) && muya_core::agents::claude_session_of(owner.pid, owner.started).as_ref() == Some(&owner.conversation);
                // Another conversation, or a name that was given in Claude since: the later one counts.
                let mut typed = None;
                let end = if !same() || title() != had {
                    Some("not given: the conversation changed")
                } else {
                    let times = m.notices.hub.get().map_or_else(Times::standard, |h| h.times);
                    let name = lock(&m.notices.names).get(&id).cloned().unwrap_or_default();
                    match m.type_when_ready(times, None, &info, &owner, &format!("/rename {name}"), &same, &|| lock(&m.notices.names).get(&id) == Some(&name), &|| {}) {
                        Typed::Held(_) => None,
                        Typed::Unconfirmed => Some("not confirmed"),
                        Typed::Delivered => {
                            typed = Some(name);
                            Some("given")
                        }
                    }
                };
                if let Some(end) = end {
                    eprintln!("muyad: the name of tab {id} for its Claude: {end}");
                    let mut names = lock(&m.notices.names);
                    // One that came while this one was typed is next.
                    if typed.is_none() || names.get(&id) == typed.as_ref() {
                        names.remove(&id);
                        return;
                    }
                }
                drop(m);
                std::thread::sleep(NAME_EVERY);
                if typed.is_some() {
                    had = title();
                }
            }
        });
        Ok(())
    }

    /// Why the owner of this agent or run has not been told yet, for the operator; `None` when nothing waits.
    pub(crate) fn message_state(&self, id: &str) -> Option<String> {
        let hub = self.notices.hub.get()?;
        let of = hub.all().into_iter().find(|n| n.id == id)?;
        let said = lock(&hub.logged).get(id).cloned().unwrap_or_default();
        let why = match said.split_once("held: ").map_or(said.as_str(), |(_, why)| why) {
            w if w.starts_with(DRAFT) || w == KEEPS => "there is unsent text in the prompt box of its session",
            w if w.starts_with("dialog") => "a question or a menu is open in its session",
            w if w.starts_with("busy") => "its session is working",
            w if w.starts_with("keys") => "someone is typing in its session",
            w if w.starts_with("the tab is closed") || w.starts_with("its program does not run") || w.starts_with("its channel is not there") => "its session is closed",
            w if w.starts_with("another conversation") => "another conversation is open in that tab",
            _ if of.due.sent => "it was typed, but its session did not take it",
            _ => "its session is not ready for a message",
        };
        Some(format!("Not delivered yet: {why}."))
    }

    pub(crate) fn has_notices(&self) -> bool {
        self.notices.hub.get().is_some_and(|h| !h.all().is_empty())
    }

    pub(crate) fn take_notice(&self, tab: &OwnerTab) -> Option<Attached> {
        let hub = self.notices.hub.get().filter(|_| !tab.outside())?;
        if lock(&hub.state).get(&tab.tab).is_some_and(|t| t.works) {
            return None;
        }
        // The broker knows a Claude by its first conversation. Without a file that names the present one, only the way that asks Claude is left.
        if tab.program == "claude" && muya_core::agents::claude_session_of(tab.pid, tab.started).as_ref() != Some(&tab.conversation) {
            return None;
        }
        let mut leaving = lock(&hub.leaving);
        let of: Vec<Notice> = hub.all().into_iter().filter(|n| n.due.attached_ms == 0 && !n.reading && n.tab.is(tab) && !leaving.contains(&n.key())).collect();
        if of.is_empty() {
            return None;
        }
        let keys: Vec<Key> = of.iter().map(Notice::key).collect();
        leaving.extend(keys.iter().cloned());
        Some(Attached { text: line(&of), keys })
    }

    pub(crate) fn notice_written(&self, a: Attached, written: bool) {
        let Some(hub) = self.notices.hub.get() else { return };
        for k in &a.keys {
            if written && hub.change(k, Change::Attached) {
                hub.write(&format!("{} {}: in the answer of a tool", k.kind.word(), k.id));
            }
        }
        lock(&hub.leaving).retain(|k| !a.keys.contains(k));
        hub.ring();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AC-17, and the end of AC-14: what is held for the handoff would arrive when nothing about the tab is known any more.
    #[test]
    fn nothing_is_typed_during_a_refresh_or_a_handoff() {
        let m = Muyad::offline(std::path::Path::new("/nonexistent"), "0.1.0+0.0.0");
        let times = Times { quiet: Duration::ZERO, ..Times::standard() };
        let hub = Hub { agents: None, crews: None, times, rung: Default::default(), holds: AtomicBool::new(false), waits: Default::default(), state: Default::default(), leaving: Default::default(), logged: Default::default(), file: None, notifier: Mutex::new(Arc::new(HelperNotifier::detect())), told: Default::default(), decisions: Default::default() };
        let info = SessionInfo { id: 1, pid: 1, cols: 80, rows: 24, end_seq: 0, exited: None, cwd: String::new(), uuid: None };
        let why = || m.may_type(hub.times.quiet, None, &info, &OwnerTab::default()).unwrap_err().0;
        assert_eq!(why(), "not recognised");
        *m.phase.lock().unwrap() = Phase::Handoff;
        assert_eq!(why(), "the terminal service is being updated");
        *m.phase.lock().unwrap() = Phase::Normal;
        *m.held.lock().unwrap() = Some(Default::default());
        assert_eq!(why(), "the terminal service is being updated");
        assert!(!m.send_now(1, b"x".to_vec()) && m.held.lock().unwrap().as_ref().unwrap().frames.is_empty(), "refused, not held");
        *m.held.lock().unwrap() = None;
        m.refresh.hold(1);
        assert_eq!(why(), "the tab is being restarted");
    }

    #[test]
    fn what_an_opencode_tab_shows_counts_more_than_how_it_was_started() {
        let which = |p, n: &str, s: &str| super::which(p, Some(n.to_string()).filter(|n| !n.is_empty()), Some(s.to_string()).filter(|s| !s.is_empty()));
        assert_eq!((which("opencode", "a", "b"), which("opencode", "a", ""), which("opencode", "", "b")), ("b".into(), "a".into(), "b".into()));
        assert_eq!((which("codex", "a", "b"), which("codex", "a", "a"), which("codex", "", "")), ("a or b".into(), "a".into(), String::new()));
    }

    #[test]
    fn nothing_is_sent_after_a_key_and_a_key_waits_for_what_is_sent() {
        let t = Arc::new(Tabs::default());
        assert_eq!(t.unless_a_key(1, 0, || true), Some(true));
        t.key(1, false);
        assert_eq!(t.unless_a_key(1, 0, || panic!("sent")), None);
        let (t2, done) = (t.clone(), Arc::new(AtomicBool::new(false)));
        let d = done.clone();
        t.unless_a_key(1, 1, || {
            std::thread::spawn(move || {
                t2.key(1, false);
                d.store(true, SeqCst);
            });
            std::thread::sleep(Duration::from_millis(100));
            !done.load(SeqCst)
        })
        .filter(|waited| *waited)
        .expect("the key waited");
    }

    #[test]
    fn one_writer_at_a_time_in_a_tab_and_keys_do_not_wait() {
        let t = Arc::new(Tabs::default());
        let first = t.typing(1);
        let _elsewhere = t.typing(2);
        let (t2, began) = (t.clone(), Instant::now());
        let second = std::thread::spawn(move || {
            let _g = t2.typing(1);
            began.elapsed()
        });
        t.key(1, false);
        t.key(1, true);
        assert_eq!((t.keys(1).count, t.keys(1).enters), (2, 1));
        assert!(began.elapsed() < Duration::from_millis(100));
        std::thread::sleep(Duration::from_millis(200));
        drop(first);
        assert!(second.join().unwrap() >= Duration::from_millis(200));
    }
}
