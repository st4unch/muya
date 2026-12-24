//! Every background agent of this Mac: who started it, its record on disk, and its process while it runs.
//! Rules: docs/prd-background-agents.md section 4.
//!
//! Lock order: the manager's lock, then a worker's. A worker's `Notify` runs with neither held.

use super::notice::{Change, Due, Kind, Notice, OwnerTab, Reason};
use super::roles::{self, Files, Ready, Roles};
use super::worker::{Engine, Worker};
use super::{Permission, Snapshot, State, Tokens};
use crate::broker::{ancestors_via, parent_of};
use crate::fsutil::{atomic_write, new_id};
use crate::schedules::kill_group;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// The broker operations agents reach over MCP. Answering a permission question is not among them.
pub const OPS: [&str; 4] = ["start_background_agent", "read_background_agents", "send_to_background_agent", "stop_background_agent"];

/// In the message of a start that was refused because all places are taken.
pub(super) const NO_ROOM: &str = "background agents are already running. Close one first.";
const MAX_RECORDS: usize = 100;
const MAX_WAIT: u64 = 50;
const MAX_TASK: usize = 4000;
const INTERRUPTED: &str = "Interrupted by a Muya restart. Send a message to continue.";

/// The place of an agent in a crew (`crew_run`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Seat {
    pub run: String,
    pub crew: String,
    /// Its instructions, beside those of the role.
    pub text: String,
    /// Used without a role.
    pub files: Files,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: String,
    pub name: String,
    pub engine: String,
    pub model: String,
    pub cwd: String,
    pub project_rules: bool,
    #[serde(default)]
    pub permission: Permission,
    /// A ready-made agent (`roles`); empty = none.
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub files: Files,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat: Option<Seat>,
    /// Muya's tools attached to it.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Why it runs on another engine than its role prefers.
    #[serde(default)]
    pub note: String,
    /// Tracked files that changed in the last turn of an agent that should only check.
    #[serde(default)]
    pub touched: Vec<String>,
    /// Its last turn was ended with `stop`, and nothing was sent since.
    #[serde(default)]
    pub halted: bool,
    /// The session that started it; empty = the operator.
    pub owner: String,
    /// That session's name when it started this agent; empty if not known.
    #[serde(default)]
    pub owner_name: String,
    /// The first message, cut for display. Never on disk: it may hold a secret.
    #[serde(skip)]
    pub task: String,
    /// Used in all processes of this agent so far.
    #[serde(default)]
    pub tokens: Tokens,
    pub session_id: String,
    pub has_history: bool,
    pub created_ms: u64,
    pub changed_ms: u64,
    pub state: State,
    pub last_reply: String,
    pub error: Option<String>,
    /// The running process, so a restarted daemon can end one it lost.
    pub pid: Option<i32>,
    /// Its owner is told when it stops. Off in records of older versions.
    #[serde(default)]
    pub notify: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice_due: Option<Due>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_tab: Option<OwnerTab>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StartReq {
    pub name: String,
    pub task: String,
    pub cwd: String,
    /// "claude" or "pi"; empty = the role's choice, or claude.
    pub engine: String,
    pub model: String,
    pub project_rules: bool,
    pub permission: Permission,
    pub role: String,
    /// Only Muya itself gives one.
    #[serde(skip)]
    pub seat: Option<Seat>,
    /// Muya's tools to attach (`tools::check`).
    pub tools: Vec<String>,
    /// Tell the owner when it stops; not given = yes.
    pub notify: Option<bool>,
    /// Only Muya itself knows it.
    #[serde(skip)]
    pub owner_tab: Option<OwnerTab>,
}

#[derive(Debug, Clone, Copy)]
pub enum Who<'a> {
    Operator,
    /// A verified session id.
    Agent(&'a str),
}

/// What an agent's process is started from.
#[derive(Debug, Clone, Default)]
pub struct Wanted {
    pub engine: String,
    pub cwd: String,
    pub model: String,
    pub project_rules: bool,
    pub permission: Permission,
    pub role_text: String,
    pub files: Files,
    /// Pi only.
    pub thinking: String,
    /// Some of Muya's tools are attached.
    pub tools: bool,
}

pub type MakeSpec = Box<dyn Fn(&Wanted) -> Result<Box<dyn Engine>, String> + Send + Sync>;

pub struct Config {
    pub file: PathBuf,
    pub idle_after: Duration,
    pub sweep_every: Duration,
    pub max_running: usize,
    pub make_spec: MakeSpec,
    /// Whether an engine can take work, for the automatic choice of a role.
    pub ready: Box<dyn Fn(&str) -> Ready + Send + Sync>,
}

impl Config {
    pub fn standard(state_dir: &Path) -> Self {
        let pi = super::pi_setup::PiHome::new(&state_dir.join("pi"));
        let for_ready = pi.clone();
        Self {
            ready: Box::new(move |e| ready(e, &for_ready)),
            file: state_dir.join("background-agents.json"),
            idle_after: Duration::from_secs(10 * 60),
            sweep_every: Duration::from_secs(30),
            max_running: 6,
            make_spec: Box::new(move |w| {
                Ok(match w.engine.as_str() {
                    "pi" => Box::new(super::pi::Spec::for_user(pi.clone(), w)?),
                    _ => Box::new(super::claude::Spec::for_user(w)?),
                })
            }),
        }
    }
}

/// A commit, and the files that differed from it.
type Look = (String, std::collections::BTreeMap<String, u64>);

struct Running {
    /// The tracked files before this turn, for an agent that should only check.
    before: Option<Look>,
    /// Used before this process started.
    spent: Tokens,
    worker: Worker,
    idle_since: Option<Instant>,
    /// This turn's question was announced already.
    asked: bool,
}

#[derive(Default)]
struct Inner {
    records: Vec<Record>,
    running: HashMap<String, Running>,
    /// The kernel's number of the first agent process of this run. Numbers only grow, so what is younger may stem from an agent.
    first: Option<u64>,
}

pub struct Manager {
    roles: Roles,
    cfg: Config,
    me: Weak<Manager>,
    changed: Box<dyn Fn() + Send + Sync>,
    inner: Mutex<Inner>,
    awaited: super::Awaited,
    answers: super::notice::Answers,
    bell: super::notice::Bell,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Manager {
    /// Reads the records, ends processes an earlier daemon left behind, and starts the idle sweep.
    /// `changed` is called after every change, with no lock held.
    pub fn open(cfg: Config, changed: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        let mut records: Vec<Record> = match std::fs::read(&cfg.file) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                // Never overwrite what could not be read.
                let _ = std::fs::rename(&cfg.file, cfg.file.with_extension("json.unreadable"));
                crate::debuglog::log(&format!("[background] records set aside: {e}"));
                vec![]
            }),
            Err(_) => vec![],
        };
        for r in &mut records {
            if let Some(pid) = r.pid.take() {
                end_leftover(pid, &r.session_id);
            }
            if matches!(r.state, State::Starting | State::Working | State::Waiting) {
                r.error = Some(INTERRUPTED.into());
                if r.notify && !r.halted {
                    r.notice_due = Some(Due::new(Reason::Interrupted, r.notice_due.as_ref()));
                }
            }
            if r.state != State::Failed {
                r.state = State::Closed;
            }
        }
        let every = cfg.sweep_every;
        let m = Arc::new_cyclic(|me: &Weak<Manager>| Self {
            roles: Roles::open(&cfg.file.with_file_name("background-roles.json")),
            cfg,
            me: me.clone(),
            changed: Box::new(changed),
            inner: Mutex::new(Inner { records, running: HashMap::new(), first: None }),
            awaited: Default::default(),
            answers: Default::default(),
            bell: Default::default(),
        });
        let _ = m.save(&m.lock());
        let weak = Arc::downgrade(&m);
        let _ = std::thread::Builder::new().name("background-idle".into()).spawn(move || loop {
            std::thread::sleep(every);
            match weak.upgrade() {
                Some(m) => m.close_idle(),
                None => return,
            }
        });
        m
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, g: &Inner) -> Result<(), String> {
        let bytes = serde_json::to_vec(&g.records).map_err(|e| e.to_string())?;
        atomic_write(&self.cfg.file, &bytes).inspect_err(|e| crate::debuglog::log(&format!("[background] records not saved: {e}")))
    }

    /// Brings the record of `id` in line with its worker.
    fn sync(&self, id: &str) {
        // A finished turn is compared before it shows as finished.
        let look = {
            let mut g = self.lock();
            let cwd = g.records.iter().find(|r| r.id == id).map(|r| r.cwd.clone());
            g.running.get_mut(id).filter(|r| matches!(r.worker.snapshot().state, State::Idle | State::Closed | State::Failed)).and_then(|r| r.before.take()).zip(cwd)
        };
        let touched = look.and_then(|((base, before), cwd)| Some(roles::touched(&before, &roles::tracked(&cwd, &base)?)));
        let (mut counted, mut due) = (None, false);
        let ended = {
            let mut g = self.lock();
            let Some(run) = g.running.get_mut(id) else { return };
            let snap = run.worker.snapshot();
            let asked = run.asked;
            run.asked = snap.state == State::Waiting || (asked && snap.state == State::Working);
            run.idle_since = (snap.state == State::Idle).then(|| run.idle_since.unwrap_or_else(Instant::now));
            let over = matches!(snap.state, State::Closed | State::Failed);
            let spent = run.spent;
            let ended = if over { g.running.remove(id) } else { None };
            if let Some(r) = g.records.iter_mut().find(|r| r.id == id) {
                let (had, was) = (r.tokens, r.state);
                apply(r, &snap, spent);
                if let Some(t) = touched {
                    r.touched = t;
                }
                if !r.role.is_empty() {
                    let more = Tokens { read: r.tokens.read.saturating_sub(had.read), cached: r.tokens.cached.saturating_sub(had.cached), written: r.tokens.written.saturating_sub(had.written) };
                    counted = Some((r.role.clone(), more, r.state == State::Failed && was != State::Failed));
                }
                if over {
                    r.pid = None;
                }
                let worked = matches!(was, State::Starting | State::Working | State::Waiting);
                let reason = match r.state {
                    State::Idle => Some(Reason::Finished),
                    State::Failed => Some(Reason::Failed),
                    State::Waiting if !asked => Some(Reason::Waiting),
                    _ => None,
                };
                if let Some(reason) = reason.filter(|_| worked && r.notify && !r.halted && r.seat.is_none()) {
                    // Saved with the state: whoever delivers it finds it after a restart too.
                    r.notice_due = Some(Due::new(reason, r.notice_due.as_ref()));
                    due = true;
                }
            }
            let _ = self.save(&g);
            ended
        };
        drop(ended);
        if let Some((role, more, failed)) = counted {
            self.roles.used(&role, more, failed);
        }
        if due {
            self.bell.ring();
        }
        (self.changed)();
    }

    fn close_idle(&self) {
        let g = self.lock();
        for r in g.running.values().filter(|r| r.idle_since.is_some_and(|t| t.elapsed() >= self.cfg.idle_after)) {
            r.worker.close();
        }
    }

    /// Starts the process of an existing record. The caller holds the lock.
    fn launch(&self, g: &mut Inner, id: &str, spec: &dyn Engine) -> Result<(), String> {
        if g.running.len() >= self.cfg.max_running {
            return Err(format!("{} {NO_ROOM}", self.cfg.max_running));
        }
        let (me, key) = (self.me.clone(), id.to_string());
        let r = g.records.iter_mut().find(|r| r.id == id).ok_or("That agent no longer exists.")?;
        let worker = Worker::start_with(
            spec,
            r.has_history.then_some(r.session_id.as_str()),
            Arc::new(move || {
                if let Some(m) = me.upgrade() {
                    m.sync(&key);
                }
            }),
        )?;
        let spent = r.tokens;
        r.pid = Some(worker.pid());
        g.first = g.first.or(Some(super::lineage::number(worker.pid()).unwrap_or(0)));
        apply(r, &worker.snapshot(), spent);
        g.running.insert(id.into(), Running { before: None, spent, worker, idle_since: None, asked: false });
        Ok(())
    }

    pub fn start(&self, who: Who, q: StartReq) -> Result<Value, String> {
        let (name, model) = (q.name.trim(), q.model.trim());
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err("Give the agent a name of 1 to 64 characters.".into());
        }
        if q.task.trim().is_empty() {
            return Err("Describe the task.".into());
        }
        if q.task.len() > super::worker::MAX_MESSAGE {
            return Err("The task is too long (256 KB at most).".into());
        }
        if !is_model(model) {
            return Err("That is not a model name.".into());
        }
        // Only the operator may lift the limits of an agent.
        let permission = match (who, q.permission) {
            (Who::Agent(_), Permission::Bypass) => Permission::Auto,
            (_, p) => p,
        };
        let role = if q.role.trim().is_empty() { None } else { Some(roles::find(&q.role)?) };
        if !["", "claude", "pi"].contains(&q.engine.trim()) {
            return Err("The engine is claude or pi.".into());
        }
        // A member without a role gets an engine and a model like a worker, and keeps its own instructions.
        let like = role.or_else(|| q.seat.as_ref().and_then(|_| roles::find("worker").ok()));
        let chosen = like.map(|r| self.roles.start(r, q.engine.trim(), model, &self.cfg.ready)).unwrap_or_else(|| roles::Start { engine: q.engine.trim().into(), model: model.into(), note: String::new() });
        let (model, note) = (chosen.model.as_str(), chosen.note);
        let files = role.map(|r| r.files).or(q.seat.as_ref().map(|s| s.files)).unwrap_or_default();
        let permission = if files == Files::Read { Permission::Auto } else { permission };
        let tools = super::tools::check(&q.tools, files)?;
        let engine = match chosen.engine.as_str() {
            "" | "claude" => "claude",
            "pi" => "pi",
            _ => return Err("The engine is claude or pi.".into()),
        };
        if !Path::new(q.cwd.trim()).is_absolute() {
            return Err("Give the folder as a full path.".into());
        }
        let cwd = std::fs::canonicalize(q.cwd.trim()).ok().filter(|p| p.is_dir()).ok_or("That folder does not exist.")?;
        let cwd = cwd.to_string_lossy().into_owned();
        let spec = (self.cfg.make_spec)(&self.with_role(role, q.seat.as_ref(), Wanted { engine: engine.into(), cwd: cwd.clone(), model: model.into(), project_rules: q.project_rules, permission, files, tools: !tools.is_empty(), ..Default::default() }))?;
        let id = new_id();
        {
            let mut g = self.lock();
            let owner = match who {
                Who::Operator => String::new(),
                Who::Agent(s) => s.to_string(),
            };
            if g.records.iter().any(|r| r.owner == owner && r.name == name && g.running.contains_key(&r.id)) {
                return Err(format!("An agent named \"{name}\" is already running. Send it a message, or use another name."));
            }
            let now = now_ms();
            g.records.push(Record {
                id: id.clone(),
                name: name.into(),
                engine: engine.into(),
                model: model.into(),
                cwd,
                project_rules: q.project_rules,
                permission,
                role: role.map(|r| r.id.to_string()).unwrap_or_default(),
                files,
                seat: q.seat.clone(),
                tools,
                note,
                touched: vec![],
                halted: false,
                owner,
                owner_name: String::new(),
                task: super::worker::cut(q.task.trim(), MAX_TASK),
                tokens: Tokens::default(),
                session_id: String::new(),
                has_history: false,
                created_ms: now,
                changed_ms: now,
                state: State::Starting,
                last_reply: String::new(),
                error: None,
                pid: None,
                notify: matches!(who, Who::Agent(_)) && q.notify != Some(false) && q.owner_tab.is_some() && q.seat.is_none(),
                notice_due: None,
                owner_tab: q.owner_tab.clone(),
            });
            if let Err(e) = self.launch(&mut g, &id, spec.as_ref()) {
                g.records.retain(|r| r.id != id);
                return Err(e);
            }
            while g.records.len() > MAX_RECORDS {
                let old = |crew: bool| g.records.iter().position(|r| !g.running.contains_key(&r.id) && (!crew || r.seat.is_some()));
                // Those of crews first: their results are in the run.
                let Some(i) = old(true).or_else(|| old(false)) else { break };
                g.records.remove(i);
            }
            // The pid must be on disk before the worker does anything, or a crash could orphan it.
            if let Err(e) = self.save(&g) {
                g.records.retain(|r| r.id != id);
                let lost = g.running.remove(&id);
                drop(g);
                drop(lost);
                return Err(format!("The agent was not started: its record could not be saved ({e})."));
            }
        }
        if let Some(r) = role {
            self.roles.started(r.id, now_ms());
        }
        if let Err(e) = self.send(who, &id, &q.task) {
            // An agent without its task would only hold a place.
            let _ = self.stop(Who::Operator, &id, true);
            return Err(e);
        }
        self.view(who, &id)
    }

    fn with_role(&self, role: Option<&roles::Role>, seat: Option<&Seat>, mut w: Wanted) -> Wanted {
        if let Some(r) = role {
            w.role_text = self.roles.text(r);
            w.thinking = if r.strong { "high" } else { "medium" }.into();
        }
        if let Some(s) = seat {
            w.role_text = format!("{}\n\n{}", w.role_text, s.text).trim().into();
        }
        w
    }

    /// Attaches more of Muya's tools. The engines read their tools when they start, so an idle agent is closed here and
    /// opened again, with its conversation, by the next message.
    pub fn attach(&self, who: Who, target: &str, tools: &[String]) -> Result<(), String> {
        let id = {
            let mut g = self.lock();
            let id = self.find(&g, who, target)?;
            let r = g.records.iter().find(|r| r.id == id).ok_or("That agent no longer exists.")?;
            let mut all = r.tools.clone();
            all.extend(tools.iter().cloned());
            let all = super::tools::check(&all, r.files)?;
            if all == r.tools {
                return Ok(());
            }
            if let Some(run) = g.running.get(&id).filter(|r| !r.worker.is_ending()) {
                if run.worker.snapshot().state != State::Idle {
                    return Err("It is still working. Wait until it is idle, or stop it, and attach the tools then.".into());
                }
                run.worker.close();
            }
            g.records.iter_mut().filter(|r| r.id == id).for_each(|r| r.tools = all.clone());
            self.save(&g)?;
            id
        };
        self.sync(&id);
        (self.changed)();
        Ok(())
    }

    /// The agent that `pid` belongs to. A process that was cut loose from its parents and may stem from an agent counts as an
    /// agent with nothing attached. (An agent that is not sandboxed can still have launchd or another app start something.)
    pub fn guest(&self, pid: i32) -> Option<super::tools::Guest> {
        let first = self.lock().first?;
        if pid <= 1 {
            return None;
        }
        let mut chain = ancestors_via(pid, parent_of);
        // SAFETY: plain getsid(2).
        chain.push(unsafe { libc::getsid(pid) });
        let g = self.lock();
        let Some((id, run)) = g.running.iter().find(|(_, r)| chain.contains(&r.worker.pid())) else {
            drop(g);
            chain.pop();
            return super::lineage::cut_loose(&chain, first).then(|| super::tools::Guest { id: String::new(), pid, cwd: String::new(), files: Files::Read, given: vec![] });
        };
        let r = g.records.iter().find(|r| r.id == *id)?;
        Some(super::tools::Guest { id: id.clone(), pid: run.worker.pid(), cwd: r.cwd.clone(), files: r.files, given: r.tools.clone() })
    }

    pub fn engine(&self, engine: &str) -> Ready {
        (self.cfg.ready)(engine)
    }

    /// No engine that could take this has anything left of its plan, though one is there.
    pub fn is_full(&self, role: &str, engine: &str) -> bool {
        let own = roles::find(role).map(|r| self.roles.start(r, engine, "", &self.cfg.ready).engine).unwrap_or_else(|_| engine.into());
        let all: &[&str] = match own.as_str() {
            "pi" => &["pi"],
            "claude" => &["claude"],
            _ => &["claude", "pi"],
        };
        let now: Vec<Ready> = all.iter().map(|e| self.engine(e)).collect();
        now.contains(&Ready::Full) && !now.contains(&Ready::Yes)
    }

    pub fn roles(&self) -> &Roles {
        &self.roles
    }

    /// The id behind `target` (an id, or an exact name), if `who` may touch it.
    fn find(&self, g: &Inner, who: Who, target: &str) -> Result<String, String> {
        let t = target.trim();
        let mine = |r: &&Record| matches!(who, Who::Operator) || matches!(who, Who::Agent(s) if s == r.owner);
        if let Some(r) = g.records.iter().find(|r| r.id == t) {
            return if mine(&r) { Ok(r.id.clone()) } else { Err("FORBIDDEN: only the session that started this agent, or the operator, can do that.".into()) };
        }
        let named: Vec<&Record> = g.records.iter().filter(mine).filter(|r| r.name == t).collect();
        let live: Vec<&&Record> = named.iter().filter(|r| g.running.contains_key(&r.id)).collect();
        match (live.as_slice(), named.as_slice()) {
            ([one], _) => Ok(one.id.clone()),
            (_, [one]) => Ok(one.id.clone()),
            (_, []) => Err(format!("No background agent of yours is called \"{t}\".")),
            _ => Err(format!("More than one agent is called \"{t}\". Use an id: {}", named.iter().map(|r| r.id.as_str()).collect::<Vec<_>>().join(", "))),
        }
    }

    /// Delivers `text`; an agent that is not running is reopened with its conversation first.
    pub fn send(&self, who: Who, target: &str, text: &str) -> Result<(), String> {
        let end = Instant::now() + Duration::from_secs(10);
        if text.trim().is_empty() {
            return Err("The message is empty.".into());
        }
        // Outside the lock: git can take a while in a large folder.
        let check = {
            let g = self.lock();
            let id = self.find(&g, who, target)?;
            let quiet = g.running.get(&id).is_none_or(|r| r.before.is_none());
            g.records.iter().find(|r| r.id == id && r.files == Files::Check && quiet).map(|r| r.cwd.clone())
        };
        let mut before = check.and_then(|cwd| {
            let base = roles::head(&cwd)?;
            let files = roles::tracked(&cwd, &base)?;
            Some((base, files))
        });
        let (mut spec, mut opened): (Option<Box<dyn Engine>>, bool) = (None, false);
        loop {
            let wanted = {
                let mut guard = self.lock();
                let g = &mut *guard;
                let id = self.find(g, who, target)?;
                if !g.running.contains_key(&id) {
                    if let Some(s) = &spec {
                        if std::mem::replace(&mut opened, true) {
                            let why = g.records.iter().find(|r| r.id == id).and_then(|r| r.error.clone());
                            return Err(why.unwrap_or_else(|| "The agent closed again right away.".into()));
                        }
                        self.launch(g, &id, s.as_ref())?;
                    }
                }
                match g.running.get_mut(&id) {
                    Some(r) if !r.worker.is_ending() => {
                        if r.before.is_none() {
                            r.before = before.take();
                        }
                        if let Some(old) = g.records.iter_mut().find(|r| r.id == id && r.seat.is_some()) {
                            old.last_reply.clear();
                            old.halted = false;
                            r.worker.forget_reply();
                        }
                        r.worker.send(text)?;
                        if let Some(rec) = g.records.iter_mut().find(|r| r.id == id) {
                            // Before the lock goes: an answer that comes at once must still count as the end of a turn.
                            rec.state = State::Working;
                            rec.halted = false;
                        }
                        drop(guard);
                        self.sync(&id);
                        return Ok(());
                    }
                    // On its way out: wait, because two processes must never share one conversation.
                    Some(_) => None,
                    None => {
                        let r = g.records.iter().find(|r| r.id == id).ok_or("That agent no longer exists.")?;
                        let w = Wanted { engine: r.engine.clone(), cwd: r.cwd.clone(), model: r.model.clone(), project_rules: r.project_rules, permission: r.permission, files: r.files, tools: !r.tools.is_empty(), ..Default::default() };
                        Some(self.with_role(roles::find(&r.role).ok(), r.seat.as_ref(), w))
                    }
                }
            };
            if let Some(w) = wanted {
                spec = Some((self.cfg.make_spec)(&w)?);
                continue;
            }
            if Instant::now() > end {
                return Err("The agent is still closing. Try again in a moment.".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Ends the current turn, or with `close` the process. The conversation stays either way.
    pub fn stop(&self, who: Who, target: &str, close: bool) -> Result<(), String> {
        let id = {
            let mut g = self.lock();
            let id = self.find(&g, who, target)?;
            match g.running.get(&id) {
                Some(r) if close => r.worker.close(),
                None if close => {}
                Some(r) if r.worker.snapshot().state != State::Idle => r.worker.stop()?,
                _ => return Err("The agent is not working right now.".into()),
            }
            if let Some(r) = g.records.iter_mut().find(|r| r.id == id) {
                r.halted = true;
            }
            id
        };
        self.sync(&id);
        Ok(())
    }

    /// The operator's answer to a permission question. There is no way here for an agent.
    pub fn answer(&self, id: &str, ask_id: &str, allow: bool) -> Result<(), String> {
        self.lock().running.get(id).ok_or("The agent is not running.")?.worker.answer(ask_id, allow)?;
        self.sync(id);
        Ok(())
    }

    /// Forgets a closed agent (operator). The engine's own transcript is not touched.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        {
            let mut g = self.lock();
            if g.running.contains_key(id) {
                return Err("Close the agent first.".into());
            }
            g.records.retain(|r| r.id != id);
            self.save(&g)?;
        }
        (self.changed)();
        Ok(())
    }

    /// Notes the name of the session that started `id`, for the operator's list.
    pub fn name_owner(&self, id: &str, name: &str) {
        {
            let mut g = self.lock();
            let Some(r) = g.records.iter_mut().find(|r| r.id == id) else { return };
            r.owner_name = super::worker::cut(name, 100);
            let _ = self.save(&g);
        }
        (self.changed)();
    }

    fn view_of(g: &Inner, r: &Record) -> Value {
        let mut v = serde_json::to_value(r).unwrap_or_default();
        if let Some(o) = v.as_object_mut() {
            for k in ["pid", "notify", "noticeDue", "ownerTab"] {
                o.remove(k);
            }
            o.insert("task".into(), json!(r.task));
            if let Some(run) = g.running.get(&r.id) {
                let s = run.worker.snapshot();
                o.insert("asks".into(), json!(s.asks));
                o.insert("unread".into(), json!(s.unread));
                o.insert("keySource".into(), json!(s.key_source));
            }
        }
        v
    }

    pub fn view(&self, who: Who, target: &str) -> Result<Value, String> {
        let g = self.lock();
        let id = self.find(&g, who, target)?;
        g.records.iter().find(|r| r.id == id).map(|r| Self::view_of(&g, r)).ok_or_else(|| "That agent no longer exists.".into())
    }

    /// Newest first.
    pub fn list(&self, who: Who) -> Vec<Value> {
        let g = self.lock();
        g.records.iter().rev().filter(|r| matches!(who, Who::Operator) || matches!(who, Who::Agent(s) if s == r.owner)).map(|r| Self::view_of(&g, r)).collect()
    }

    /// `ring` is called when a notice became due or can be delivered again, possibly with a lock held: it must not call back.
    pub fn on_notice(&self, ring: impl Fn() + Send + Sync + 'static) {
        self.bell.set(ring);
    }

    /// The notices that have not reached their owners.
    pub fn notices(&self) -> Vec<Notice> {
        let g = self.lock();
        g.records.iter().filter_map(|r| Some((r, r.notice_due.clone()?, r.owner_tab.clone()?))).map(|(r, due, tab)| Notice {
            kind: Kind::Agent,
            id: r.id.clone(),
            name: r.name.clone(),
            owner: r.owner.clone(),
            owner_name: r.owner_name.clone(),
            tab,
            due,
            reading: self.awaited.has(&r.id) || self.answers.has(&r.id),
        }).collect()
    }

    /// `false`: that notice is no longer due, or it could not be written down.
    pub fn change_notice(&self, id: &str, since_ms: u64, change: Change) -> bool {
        let mut g = self.lock();
        g.records.iter_mut().find(|r| r.id == id).is_some_and(|r| change.on(&mut r.notice_due, since_ms)) && self.save(&g).is_ok()
    }

    /// The answer about `id` was written to its owner, or could not be.
    pub fn answered(&self, id: &str, written: bool) {
        if let Some(since) = self.answers.end(id) {
            if written {
                self.change_notice(id, since, Change::Ended);
            }
            self.bell.ring();
        }
    }

    /// What is due about `id` right now, if `tab` is its owner's. A caller's name is not enough: tab numbers come again.
    pub(crate) fn due_for(&self, id: &str, tab: Option<&OwnerTab>) -> Option<u64> {
        let g = self.lock();
        let r = g.records.iter().find(|r| r.id == id)?;
        r.owner_tab.as_ref().zip(tab).filter(|(o, t)| o.is(t))?;
        r.notice_due.as_ref().map(|d| d.since_ms)
    }

    /// The owner acted on `id`, so what was due before needs no message. A notice that came meanwhile stays.
    pub(crate) fn drop_due(&self, id: &str, since_ms: Option<u64>) {
        if let Some(since) = since_ms {
            self.change_notice(id, since, Change::Ended);
        }
    }

    /// One broker request of `OPS`. `caller` is the verified session, `pid` the peer process.
    pub fn agent_op(&self, line: &str, caller: &str, pid: Option<i32>) -> Value {
        self.agent_op_in(line, caller, pid, None)
    }

    /// [`agent_op`](Self::agent_op) of a caller in the Muya tab `tab`.
    pub fn agent_op_in(&self, line: &str, caller: &str, pid: Option<i32>, tab: Option<OwnerTab>) -> Value {
        let r = (|| -> Result<Value, String> {
            let v: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
            if pid.is_some_and(|p| self.guest(p).is_some()) {
                return Err("FORBIDDEN: a background agent cannot use background agents.".into());
            }
            if caller.is_empty() {
                return Err("UNVERIFIED_CALLER: only an agent in a Muya tab can use background agents.".into());
            }
            let (who, target) = (Who::Agent(caller), v["target"].as_str().unwrap_or_default());
            match v["op"].as_str().unwrap_or_default() {
                "start_background_agent" => {
                    let mut q: StartReq = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
                    q.owner_tab = tab.clone();
                    let notify = q.notify != Some(false) && tab.is_some();
                    let mut out = json!({"agent": self.start(who, q)?, "notify": notify});
                    if notify && tab.as_ref().is_some_and(OwnerTab::outside) {
                        out["way"] = json!("channel");
                    }
                    if tab.is_none() {
                        out["notifyReason"] = json!("No Muya tab runs this session, so nothing can be sent to it. Read the result with read_background_agents.");
                    }
                    Ok(out)
                }
                "read_background_agents" if target.trim().is_empty() => Ok(json!({"agents": self.list(who)})),
                "read_background_agents" => {
                    let wait = v["waitSeconds"].as_u64().unwrap_or(0).min(MAX_WAIT);
                    let end = Instant::now() + Duration::from_secs(wait);
                    let id = self.find(&self.lock(), who, target)?;
                    let mine = |r: &Record| r.owner_tab.as_ref().zip(tab.as_ref()).is_some_and(|(o, t)| o.is(t));
                    let _waiter = (wait > 0 && self.lock().records.iter().any(|r| r.id == id && mine(r))).then(|| self.awaited.wait(&id));
                    loop {
                        let a = self.view(who, target)?;
                        // A permission question ends the wait too: only the operator can move it on.
                        let stopped = !matches!(a["state"].as_str(), Some("starting" | "working"));
                        if stopped || Instant::now() >= end {
                            if let Some(since) = self.due_for(&id, tab.as_ref()).filter(|_| stopped) {
                                self.answers.begin(&id, since);
                            }
                            return Ok(json!({"agent": a}));
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
                "send_to_background_agent" => {
                    let tools: Option<Vec<String>> = serde_json::from_value(v["tools"].clone()).map_err(|e| format!("`tools` must be a list of names: {e}"))?;
                    let tools = tools.unwrap_or_default();
                    let text = v["text"].as_str().unwrap_or_default();
                    // A name can stop being clear once the agent is closed to get its tools.
                    let id = self.find(&self.lock(), who, target)?;
                    let target = id.as_str();
                    if !tools.is_empty() && !text.trim().is_empty() {
                        self.attach(who, target, &tools)?;
                    }
                    let before = self.due_for(target, tab.as_ref());
                    self.send(who, target, text)?;
                    self.drop_due(target, before);
                    Ok(json!({"agent": self.view(who, target)?}))
                }
                "stop_background_agent" => {
                    let id = self.find(&self.lock(), who, target)?;
                    let before = self.due_for(&id, tab.as_ref());
                    self.stop(who, &id, v["close"] == true)?;
                    self.drop_due(&id, before);
                    Ok(json!({"agent": self.view(who, &id)?}))
                }
                o => Err(format!("unknown op '{o}'")),
            }
        })();
        match r {
            Ok(mut v) => {
                // The caller wrote the task and knows who it is: repeating both would only cost it tokens.
                let brief = |a: &mut Value| {
                    if let Some(o) = a.as_object_mut() {
                        o.remove("seat");
                        o.remove("task");
                        o.remove("ownerName");
                    }
                };
                v.get_mut("agent").into_iter().for_each(brief);
                v.get_mut("agents").and_then(Value::as_array_mut).into_iter().flatten().for_each(brief);
                v["ok"] = json!(true);
                v
            }
            Err(e) => json!({"ok": false, "error": e}),
        }
    }
}

fn apply(r: &mut Record, s: &Snapshot, spent: Tokens) {
    r.tokens = spent + s.tokens;
    r.session_id = s.session_id.clone();
    r.has_history = s.has_history;
    r.state = s.state;
    if !s.last_reply.is_empty() || s.state == State::Idle {
        r.last_reply = s.last_reply.clone();
    }
    r.error = s.error.clone();
    r.changed_ms = now_ms();
}

pub(super) fn is_model(m: &str) -> bool {
    !m.starts_with('-') && m.len() <= 100 && m.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:/[]@".contains(c))
}

fn ready(engine: &str, pi: &super::pi_setup::PiHome) -> Ready {
    let there = if engine == "pi" { pi.signed_in() && pi.command().is_ok() } else { super::claude::connection()["signedIn"] == true };
    if !there {
        return Ready::No;
    }
    let plans = super::usage::usage(engine == "pi");
    let plan = &plans[if engine == "pi" { "chatgpt" } else { "claude" }];
    let full = plan.as_array().into_iter().flatten().any(|w| w["used"].as_f64().is_some_and(|u| u >= 95.0));
    if full { Ready::Full } else { Ready::Yes }
}

/// Ends `pid` only if it still is the process of conversation `session_id`: pids are reused.
fn end_leftover(pid: i32, session_id: &str) {
    if pid <= 1 || session_id.is_empty() {
        return;
    }
    let args = std::process::Command::new("/bin/ps").args(["-ww", "-o", "command=", "-p", &pid.to_string()]).output();
    if args.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(session_id)) {
        kill_group(pid, libc::SIGTERM);
        std::thread::sleep(Duration::from_millis(500));
        kill_group(pid, libc::SIGKILL);
    }
}
