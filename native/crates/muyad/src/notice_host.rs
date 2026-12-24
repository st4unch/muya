//! Tells the session that started a background agent or a crew run how it ended (docs/prd-background-agent-notify.md): through
//! Claude's channel, or as one line typed into its tab once that is ready. The answer of its next tool call is the third way (`broker_host`).
//! The records of the agents are the queue; what is here is only when to look, and one careful way to type.

use crate::actor::Cmd;
use crate::prompt_watch::{HelperNotifier, Notifier};
use crate::ready::{self, Look};
use crate::{Muyad, Phase};
use muya_core::background::crew_run::Crews;
use muya_core::background::manager::{now_ms, Manager};
use muya_core::background::notice::{ancestors, clean, line, Attached, Change, Key, Kind, Notice, OwnerTab};
use muya_core::cli_version;
use muya_proto::SessionInfo;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// A screen that changes all the time is looked at this often.
const SETTLE: Duration = Duration::from_millis(150);
/// opencode shows a longer paste as a short stand-in, and then the line cannot be checked.
const OPENCODE_PASTE: usize = 120;
/// Seconds until the state of a tab is surely about the program that runs there now.
const STATE_SETTLED: u64 = 5;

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
    pub confirm: Duration,
}

impl Times {
    pub fn standard() -> Self {
        let s = Duration::from_secs;
        #[allow(unused_mut)]
        let mut t = Self { quiet: s(2), gap: s(30), look: s(30), grace: s(60), operator: s(600), confirm: s(2) };
        #[cfg(feature = "test-hooks")]
        for (name, v) in [("QUIET", &mut t.quiet), ("GAP", &mut t.gap), ("LOOK", &mut t.look), ("GRACE", &mut t.grace), ("OPERATOR", &mut t.operator), ("CONFIRM", &mut t.confirm)] {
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
}

impl Default for Tabs {
    fn default() -> Self {
        Self { since: Instant::now(), keys: Mutex::default(), typing: Arc::default(), hub: OnceLock::new() }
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
    times: Times,
    rung: (Mutex<bool>, Condvar),
    holds: AtomicBool,
    /// Tabs with a held notice, by session id.
    waits: Mutex<HashSet<u64>>,
    state: Mutex<HashMap<String, Tab>>,
    /// Notices in an answer that is being written.
    leaving: Mutex<HashSet<Key>>,
    logged: Mutex<HashMap<String, String>>,
    notifier: Mutex<Arc<dyn Notifier>>,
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
}

enum End {
    Delivered,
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
        n
    }

    fn change(&self, k: &Key, c: Change) -> bool {
        match k.kind {
            Kind::Agent => self.agents.as_ref().is_some_and(|m| m.change_notice(&k.id, k.since_ms, c)),
            Kind::Crew => self.crews.as_ref().is_some_and(|m| m.change_notice(&k.id, k.since_ms, c)),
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

    /// No name and no text of anyone. A notice that stays held for the same reason is written once.
    fn log(&self, of: &[Notice], tab: Option<u64>, what: &str) {
        let mut l = lock(&self.logged);
        for n in of {
            let to = format!("tab {}: {what}", tab.map_or("-".into(), |t| t.to_string()));
            if l.insert(n.id.clone(), to.clone()).as_ref() != Some(&to) {
                eprintln!("muyad: notice: {} {}: {to}", n.kind.word(), n.id);
            }
        }
    }
}

impl Muyad {
    /// Starts telling owners. Call once, after the sessions are known.
    pub fn start_notices(self: &Arc<Self>, agents: Option<Arc<Manager>>, crews: Option<Arc<Crews>>, times: Times) {
        let hub = Arc::new(Hub {
            agents,
            crews,
            times,
            rung: Default::default(),
            holds: AtomicBool::new(false),
            waits: Default::default(),
            state: Default::default(),
            leaving: Default::default(),
            logged: Default::default(),
            notifier: Mutex::new(Arc::new(HelperNotifier::detect())),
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
        for n in all.iter().filter(|n| !n.due.told) {
            next = next.min(hub.times.operator.saturating_sub(Duration::from_millis(now.saturating_sub(n.due.since_ms))));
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
        // A Claude that does not say it is asked before typing, when everything else fits.
        if !owner.is(&now) && !(owner.program == "claude" && now.conversation.is_empty()) {
            hub.log(&of, Some(info.id), "held: another conversation");
            return None;
        }
        if self.told_by_channel(hub, info, &of, &now) {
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
        if let Err((why, again)) = self.may_type(hub, info, &owner) {
            hub.log(&of, Some(info.id), &format!("held: {why} ({})", owner.program));
            return again;
        }
        lock(&hub.state).entry(owner.tab.clone()).or_default().works = true;
        let (me, hub, info) = (self.clone(), hub.clone(), info.clone());
        std::thread::spawn(move || {
            let end = me.type_notice(&hub, &info, &owner, &of);
            {
                let mut state = lock(&hub.state);
                let t = state.entry(owner.tab.clone()).or_default();
                t.works = false;
                match &end {
                    End::Delivered | End::Unconfirmed => t.typed = Some(Instant::now()),
                    End::Other(o) => t.other = Some((o.pid, o.started, keys.enters)),
                    End::Held(_) => {}
                }
                // Each try may start a process, so a Claude that is not listed is not asked again at once.
                t.again = match &end {
                    End::Held(w) if w.contains("claude agents") => Some(Instant::now() + hub.times.look),
                    End::Held(_) => Some(Instant::now() + Duration::from_secs(1)),
                    _ => None,
                };
            }
            let what = match &end {
                End::Delivered => "typed: delivered".into(),
                End::Unconfirmed => "typed: unconfirmed".into(),
                End::Held(why) => format!("held: {why}"),
                End::Other(_) => "held: another conversation".into(),
            };
            hub.log(&of, Some(info.id), &what);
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
        if program == "opencode" && named.is_some() || !known || now_ms() / 1000 < p.started as u64 + STATE_SETTLED {
            return named.unwrap_or_default();
        }
        let state = self.ask(id, |reply| Cmd::Screen { reply }).unwrap_or_default();
        let v: serde_json::Value = serde_json::from_str(&state).unwrap_or_default();
        let shown = v["agentSessionId"].as_str().filter(|_| v["agentKind"] == program).map(str::to_string);
        // Codex can have gone on to a new one. Where the two differ it is nobody's.
        match (named, shown) {
            (Some(n), Some(s)) if n != s => format!("{n} or {s}"),
            (n, s) => s.or(n).unwrap_or_default(),
        }
    }

    /// Claude's own channel, if the listener is the Claude of the owner's tab: the same conversation can be open in a second one.
    fn told_by_channel(&self, hub: &Hub, info: &SessionInfo, of: &[Notice], now: &OwnerTab) -> bool {
        let owner = &of[0].owner;
        if now.program != "claude" || !muya_core::broker::channel_pid(owner).is_some_and(|p| ancestors(p).contains(&now.pid)) {
            return false;
        }
        if !hub.claim(of) {
            return false;
        }
        if muya_core::background::tell(owner, of[0].kind.word(), &clean(&of[0].name), &line(of)) {
            hub.end(of);
            hub.log(of, Some(info.id), "channel: delivered");
            return true;
        }
        hub.release(of);
        false
    }

    fn look(&self, id: u64, program: &str) -> Look {
        self.screen_cells(id).map(|(s, _)| ready::look(program, &s)).unwrap_or_default()
    }

    /// `Err`: why not, and when it may change without anything moving.
    fn may_type(&self, hub: &Hub, info: &SessionInfo, owner: &OwnerTab) -> Result<(), (&'static str, Option<Duration>)> {
        if self.refresh.holds(info.id) {
            return Err(("the tab is being restarted", Some(Duration::from_secs(1))));
        }
        if self.phase() != Phase::Normal || self.input_is_held() {
            return Err(("the terminal service is being updated", Some(Duration::from_secs(1))));
        }
        let quiet = hub.times.quiet.saturating_sub(self.notices.keys(info.id).last.elapsed());
        if !quiet.is_zero() {
            return Err(("keys", Some(quiet)));
        }
        self.look(info.id, &owner.program).holds().map_or(Ok(()), |why| Err((why, None)))
    }

    fn type_notice(&self, hub: &Hub, info: &SessionInfo, owner: &OwnerTab, of: &[Notice]) -> End {
        let _typing = self.notices.typing(info.id);
        let id = info.id;
        let held = |why: &str| End::Held(why.into());
        let Some(mut now) = self.owner_now(info, owner) else { return held("its program does not run there") };
        if owner.program == "claude" {
            match muya_core::agents::claude_session_in(info.pid) {
                Ok(Some(s)) => now.conversation = s,
                Ok(None) => return held("not in the list of claude agents"),
                Err(_) => return held("claude agents did not answer"),
            }
        }
        if !owner.is(&now) {
            return End::Other(now);
        }
        // The question to Claude took a moment: everything is looked at again.
        if let Err((why, _)) = self.may_type(hub, info, owner) {
            return held(why);
        }
        let same = || self.owner_now(info, owner).is_some_and(|n| (n.pid, n.started) == (now.pid, now.started));
        let count = self.notices.keys(id).count;
        let undisturbed = || self.notices.keys(id).count == count && !self.refresh.holds(id) && self.phase() == Phase::Normal && same();
        if !undisturbed() || !hub.claim(of) {
            return held("something changed");
        }
        let text = line(of);
        let size = if owner.program == "opencode" { OPENCODE_PASTE } else { usize::MAX };
        let all: Vec<char> = text.chars().collect();
        for (i, part) in all.chunks(size.min(all.len())).enumerate() {
            let part: String = part.iter().collect();
            if !self.ask(id, |reply| Cmd::Paste { text: part, reply }).is_some_and(|p| self.send_now(id, p)) {
                if i > 0 {
                    return End::Unconfirmed;
                }
                hub.release(of);
                return held("the terminal service is being updated");
            }
        }
        let seen = |ok: &dyn Fn(&Look) -> bool| {
            let end = Instant::now() + hub.times.confirm;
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
        let there = |l: &Look| !l.asks && l.holds_only(&text);
        let key = |k: &str| self.ask(id, |reply| Cmd::Key { key: k.into(), mods: 0, text: None, reply }).is_some_and(|b| self.send_now(id, b));
        if seen(&there) {
            for _ in 0..2 {
                // As in `type_text`: a fast Enter counts as part of the paste. The last look is after the pause.
                std::thread::sleep(Duration::from_millis(150));
                if !undisturbed() || !there(&self.look(id, &owner.program)) || !key("enter") {
                    break;
                }
                if seen(&|l| l.text.is_some() && (l.busy || l.text.as_deref() == Some(""))) {
                    hub.end(of);
                    return End::Delivered;
                }
            }
        }
        // What is ours goes away again, but only if the box holds nothing else.
        if same() && there(&self.look(id, &owner.program)) {
            for _ in 0..all.len() {
                if !key("backspace") {
                    break;
                }
            }
            seen(&|l| l.text.as_deref() == Some(""));
        }
        End::Unconfirmed
    }

    /// AC-20: once per notice; the mark is on disk before the notification.
    fn tell_operator(&self, hub: &Arc<Hub>, all: &[Notice]) {
        let late: Vec<&Notice> = all.iter().filter(|n| !n.due.told && now_ms().saturating_sub(n.due.since_ms) >= hub.times.operator.as_millis() as u64).collect();
        let mut out = Vec::new();
        for n in late {
            if !hub.change(&n.key(), Change::Told) {
                continue;
            }
            let info = self.sessions().into_iter().find(|s| s.uuid.as_deref() == Some(&n.tab.tab));
            let named = info.as_ref().and_then(|i| self.term_names.lock().unwrap().get(&i.id).cloned());
            let folder = info.as_ref().and_then(|i| std::path::Path::new(&i.cwd).file_name().map(|f| f.to_string_lossy().into_owned()));
            let tab = Some(n.owner_name.clone()).filter(|t| !t.trim().is_empty()).or(named).or(folder).unwrap_or_else(|| "its tab".into());
            let what = if n.kind == Kind::Crew { "Crew run of" } else { "Background agent" };
            hub.log(std::slice::from_ref(n), info.as_ref().map(|i| i.id), "the operator was told");
            out.push((info.map_or(0, |i| i.id), format!("{what} \"{}\" stopped or needs you, and \"{}\" could not be told.", clean(&n.name), clean(&tab))));
        }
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
        let info = self.sessions().into_iter().find(|s| s.exited.is_none() && chain.contains(&s.pid))?;
        // The child of the tab's shell that everything else hangs below, or the program itself where a tab has no shell.
        let at = chain.iter().position(|p| *p == info.pid)?;
        let p = cli_version::proc(if at > 0 { chain[at - 1] } else { info.pid })?;
        let program = if caller.starts_with("codex-tab-") { "codex" } else if caller.starts_with("opencode-tab-") { "opencode" } else { "claude" };
        let mut conversation = self.conversation_of(info.id, program, &p, true);
        if program == "claude" && conversation.is_empty() {
            conversation = caller.to_string();
        }
        Some(OwnerTab { tab: info.uuid?, program: program.into(), pid: p.pid, started: p.started, conversation })
    }

    pub(crate) fn has_notices(&self) -> bool {
        self.notices.hub.get().is_some_and(|h| !h.all().is_empty())
    }

    pub(crate) fn take_notice(&self, tab: &OwnerTab) -> Option<Attached> {
        let hub = self.notices.hub.get()?;
        if lock(&hub.state).get(&tab.tab).is_some_and(|t| t.works) {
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
                eprintln!("muyad: notice: {} {}: in the answer of a tool", k.kind.word(), k.id);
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
        let hub = Hub { agents: None, crews: None, times, rung: Default::default(), holds: AtomicBool::new(false), waits: Default::default(), state: Default::default(), leaving: Default::default(), logged: Default::default(), notifier: Mutex::new(Arc::new(HelperNotifier::detect())) };
        let info = SessionInfo { id: 1, pid: 1, cols: 80, rows: 24, end_seq: 0, exited: None, cwd: String::new(), uuid: None };
        let why = || m.may_type(&hub, &info, &OwnerTab::default()).unwrap_err().0;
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
