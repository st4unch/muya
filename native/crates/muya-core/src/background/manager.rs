//! Every background agent of this Mac: who started it, its record on disk, and its process while it runs.
//! Rules: docs/prd-background-agents.md section 4.
//!
//! Lock order: the manager's lock, then a worker's. A worker's `Notify` runs with neither held.

mod tool_requests;
pub(crate) use tool_requests::ToolCall;

use tool_requests::{Pending, Restart};
use super::notice::{Change, Due, Kind, Notice, OwnerTab, Reason};
use super::notice::drop_answered;
use super::pi::{ModelAccess, RunGrant};
use super::handed::{agent_key, run_key};
use super::providers::{DefaultModel, Providers, Runs};
use super::roles::{self, Files, Ready, Roles};
use super::waits::{self, Held, Waits};
use super::worker::{Engine, Worker};
use super::{Permission, Snapshot, State, Tokens};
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
const RULES_WITH_SIGN_IN: &str = "The project's rules cannot be combined with the sign-in from your Claude Code settings. Start without them, or sign in to Claude.";
/// In the state folder: one settings file per running Claude agent with that sign-in.
const SIGN_IN_FILES: &str = "claude-settings";
pub(super) const ONLY_PI: &str = "This model works only with Pi.";
const OWN_FOLDER: &str = "Pi cannot work in this folder, because Muya's own files are in it. Choose a project folder.";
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
    /// The session that started the run; the member's own record names none. None: seated by an older Muya, which did
    /// not note it.
    pub owner: Option<String>,
    /// The run was given Password Store entries.
    pub limited: bool,
    /// Whether this member was explicitly started with no groups, before defaults were resolved.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_tools: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_defaults: Option<Vec<String>>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub used_servers: Vec<String>,
    #[serde(default, skip_serializing_if = "tool_requests::zero")]
    tool_asks: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    refused_groups: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    requested_groups: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    no_tools: bool,
    /// Those of `tools` that nobody chose for this agent: they came from the operator's defaults.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by_default: Vec<String>,
    /// It was started with `secrets`: it can name only entries on its list, and none once that has ended. The list itself
    /// is in memory only (`handed`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub limited: bool,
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
    /// None inherits the operator's defaults; an empty list attaches nothing.
    pub tools: Option<Vec<String>>,
    /// Names of Password Store entries it may use (`handed`).
    pub secrets: Vec<String>,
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
    /// The session it works for, for providers that an agent added; empty = the operator.
    pub owner: String,
    /// Pi only: keeps its `models.json` and its environment.
    pub providers: Option<Arc<Providers>>,
    /// Pi only, for a custom model.
    pub access: Option<ModelAccess>,
    /// Claude only: the settings file of this run, when the sign-in of the user's settings is passed on (§7.9).
    pub sign_in: Option<PathBuf>,
}

pub type MakeSpec = Box<dyn Fn(&Wanted) -> Result<Box<dyn Engine>, String> + Send + Sync>;

pub struct Config {
    pub file: PathBuf,
    pub idle_after: Duration,
    pub sweep_every: Duration,
    pub max_running: usize,
    pub make_spec: MakeSpec,
    /// The note for a Claude model that is not listed; it asks the installed CLI, so a fake engine replaces it.
    pub unlisted: Box<dyn Fn(bool, &str) -> Option<String> + Send + Sync>,
    /// Whether an engine can take work, for the automatic choice of a role.
    pub ready: Box<dyn Fn(&str) -> Ready + Send + Sync>,
    /// Muya's state folder, which Pi never works in (§9 of docs/prd-agent-model-providers.md).
    pub state_dir: PathBuf,
    /// Custom model providers; None = there are none.
    pub providers: Option<Arc<Providers>>,
}

impl Config {
    pub fn standard(state_dir: &Path) -> Self {
        let pi = super::pi_setup::PiHome::new(&state_dir.join("pi"));
        let for_ready = pi.clone();
        #[allow(unused_mut)]
        let (mut idle_after, mut sweep_every) = (Duration::from_secs(10 * 60), Duration::from_secs(30));
        #[cfg(feature = "test-hooks")]
        for (name, value) in std::env::var("MUYA_TEST_MODEL_LIMITS").unwrap_or_default().split(',').filter_map(|p| p.split_once('=')) {
            match (name.trim(), value.parse().map(Duration::from_millis)) {
                ("agent_idle_ms", Ok(ms)) => (idle_after, sweep_every) = (ms, Duration::from_millis(50)),
                _ => {}
            }
        }
        Self {
            ready: Box::new(move |e| ready(e, &for_ready, false)),
            file: state_dir.join("background-agents.json"),
            state_dir: state_dir.into(),
            providers: None,
            unlisted: Box::new(super::models::unlisted_note),
            idle_after,
            sweep_every,
            max_running: 6,
            make_spec: Box::new(move |w| {
                Ok(match w.engine.as_str() {
                    "pi" => Box::new(super::pi::Spec::for_user(pi.clone(), w)?),
                    _ => match (super::claude::Spec::for_user(w)?, &w.sign_in) {
                        (spec, Some(file)) => Box::new(super::claude::SignedIn::new(spec, file.clone())),
                        (spec, None) => Box::new(spec),
                    },
                })
            }),
        }
    }

    /// With custom providers: Claude is also ready by the sign-in of the user's settings, when that switch is on.
    pub fn with_providers(mut self, providers: Option<Arc<Providers>>) -> Self {
        let (pi, asked) = (super::pi_setup::PiHome::new(&self.state_dir.join("pi")), providers.clone());
        self.ready = Box::new(move |e| ready(e, &pi, asked.as_ref().is_some_and(|p| p.claude_user_sign_in())));
        self.providers = providers;
        self
    }
}

/// A commit, and the files that differed from it.
type Look = (String, std::collections::BTreeMap<String, u64>);

/// The grant of a running agent, revoked with it.
struct Access(Arc<RunGrant>);

impl Drop for Access {
    fn drop(&mut self) {
        self.0.revoke();
    }
}

/// An engine that was made ready outside the lock, and the access that goes with it.
struct Prepared {
    spec: Box<dyn Engine>,
    grant: Option<Arc<RunGrant>>,
}

struct Running {
    access: Option<Access>,
    /// The tracked files before this turn, for an agent that should only check.
    before: Option<Look>,
    /// Used before this process started.
    spent: Tokens,
    worker: Worker,
    idle_since: Option<Instant>,
    /// This turn's question was announced already.
    asked: bool,
    ask_since: Option<u64>,
    /// Counts the turns that ended or were stopped: a held call belongs to one of them.
    turn: u64,
    calls: Arc<std::sync::atomic::AtomicUsize>,
    /// The permissions this engine started with, even while an approval is being saved.
    given: Vec<String>,
    /// Why Muya ended it; it wins over what the engine says.
    failed: Option<&'static str>,
    restart_error: Option<String>,
}

/// How many programs of agents can run at a time.
const MAX_CHILDREN: usize = 512;

/// A program this process started for an agent: its pid with the kernel's number, the agent's id, and the kernel's number of the
/// agent's process at that time. The agent can be opened again later, with other tools.
struct Child {
    pid: i32,
    number: u64,
    agent: String,
    run: Option<u64>,
}

/// Forgets those that have ended, and only those: one that still runs and is not known would count as nobody's.
fn room_for_child(children: &mut Vec<Child>) -> std::io::Result<()> {
    children.retain(|c| super::lineage::number(c.pid) == Some(c.number));
    if children.len() < MAX_CHILDREN {
        return Ok(());
    }
    Err(std::io::Error::other("too many programs of background agents are running; wait until some have ended"))
}

fn origin_file(records: &Path) -> PathBuf {
    records.with_file_name("background-origin.json")
}

#[derive(Default)]
struct Inner {
    records: Vec<Record>,
    running: HashMap<String, Running>,
    /// Since when programs of agents exist; also from an earlier daemon.
    origin: Option<super::lineage::Origin>,
    children: Vec<Child>,
    tool_requests: HashMap<String, Pending>,
    restarts: HashMap<String, Restart>,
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
    tester: std::sync::OnceLock<Arc<super::provider_test::Tester>>,
    waits: Waits,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Manager {
    /// Reads the records, ends processes an earlier daemon left behind, and starts the idle sweep.
    /// `changed` is called after every change, with no lock held.
    pub fn open(cfg: Config, changed: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        // Settings files that a killed daemon left behind.
        if cfg.state_dir.is_absolute() {
            let _ = std::fs::remove_dir_all(cfg.state_dir.join(SIGN_IN_FILES));
            super::claude::set_settings_dir(cfg.state_dir.join(SIGN_IN_FILES));
        }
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
        let (every, origin) = (cfg.sweep_every, super::lineage::Origin::load(&origin_file(&cfg.file)));
        let m = Arc::new_cyclic(|me: &Weak<Manager>| Self {
            roles: Roles::open(&cfg.file.with_file_name("background-roles.json")),
            cfg,
            me: me.clone(),
            changed: Box::new(changed),
            inner: Mutex::new(Inner { records, origin, ..Default::default() }),
            awaited: Default::default(),
            answers: Default::default(),
            bell: Default::default(),
            tester: Default::default(),
            waits: Default::default(),
        });
        let _ = m.save(&m.lock());
        if let Some(providers) = &m.cfg.providers {
            providers.set_runs(Arc::new(Users(Arc::downgrade(&m))));
        }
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
        // Asked without the lock: it can start Claude Code.
        let refused = self.lock().running.get(id).map(|r| r.worker.snapshot()).is_some_and(|s| s.state == State::Failed && s.refused_model);
        let hint = refused.then(|| super::models::refused_hint(self.claude_switch()));
        let (mut counted, mut due, mut unsaid) = (None, false, false);
        let ended = {
            let mut g = self.lock();
            let Some(run) = g.running.get_mut(id) else { return };
            let snap = run.worker.snapshot();
            let asked = run.asked;
            run.ask_since = (!snap.asks.is_empty()).then(|| run.ask_since.unwrap_or_else(now_ms));
            run.asked = snap.state == State::Waiting || (asked && snap.state == State::Working);
            run.idle_since = (snap.state == State::Idle).then(|| run.idle_since.unwrap_or_else(Instant::now));
            let over = matches!(snap.state, State::Closed | State::Failed);
            let (spent, failed, restart_error) = (run.spent, run.failed, run.restart_error.clone());
            if over || snap.state == State::Idle {
                // Its turn is over, so nobody is there to take the result of a call that still waits.
                run.turn += 1;
                self.waits.cancel(id);
                g.tool_requests.remove(id);
            }
            let restarting = g.restarts.contains_key(id);
            let ended = if over { g.running.remove(id) } else { None };
            if let Some(r) = g.records.iter_mut().find(|r| r.id == id) {
                let (had, was) = (r.tokens, r.state);
                apply(r, &snap, spent);
                if let Some(why) = failed {
                    (r.state, r.error) = (State::Failed, Some(why.into()));
                }
                if let Some(error) = restart_error {
                    (r.state, r.error) = (State::Closed, Some(error));
                }
                if let Some(hint) = &hint {
                    r.error = r.error.take().map(|e| format!("{e} {hint}"));
                }
                if let Some(t) = touched {
                    r.touched = t;
                }
                if !r.role.is_empty() {
                    let more = Tokens { read: r.tokens.read.saturating_sub(had.read), cached: r.tokens.cached.saturating_sub(had.cached), written: r.tokens.written.saturating_sub(had.written) };
                    counted = Some((r.role.clone(), more, r.state == State::Failed && was != State::Failed));
                }
                if restarting && matches!(snap.state, State::Idle | State::Closed) {
                    // A daemon interruption in the gap is still an interrupted turn.
                    r.state = State::Working;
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
                if let Some(reason) = reason.filter(|_| (!restarting || snap.state == State::Failed) && worked && r.notify && !r.halted && r.seat.is_none()) {
                    // Saved with the state: whoever delivers it finds it after a restart too.
                    r.notice_due = Some(Due::new(reason, r.notice_due.as_ref()));
                    due = true;
                }
                unsaid = !restarting && r.state == State::Working && drop_answered(&mut r.notice_due);
            }
            if let Some(run) = g.running.get_mut(id).filter(|_| unsaid) {
                run.asked = false;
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
        let mut g = self.lock();
        let idle = self.cfg.idle_after;
        let g = &mut *g;
        for (_, r) in g.running.iter_mut().filter(|(id, r)| !g.restarts.contains_key(*id) && r.idle_since.is_some_and(|t| t.elapsed() >= idle)) {
            r.close();
        }
    }

    /// What an agent's process is started from, with its access to a custom model. Never under the manager's lock:
    /// the providers call back into it.
    fn prepare(&self, run: &str, mut w: Wanted) -> Result<Prepared, String> {
        let custom = w.model.starts_with("muya-");
        if w.engine != "pi" {
            if custom {
                return Err(ONLY_PI.into());
            }
            if w.engine == "claude" && self.cfg.providers.as_ref().is_some_and(|p| p.claude_user_sign_in()) {
                if w.project_rules {
                    return Err(RULES_WITH_SIGN_IN.into());
                }
                w.sign_in = Some(self.cfg.state_dir.join(SIGN_IN_FILES).join(format!("{run}.json")));
            }
            return Ok(Prepared { spec: (self.cfg.make_spec)(&w)?, grant: None });
        }
        let free = w.permission == Permission::Bypass && w.files != Files::Read;
        if !free && super::sandbox::overlaps(&self.cfg.state_dir, w.cwd.as_ref()) {
            return Err(OWN_FOLDER.into());
        }
        w.providers = self.cfg.providers.clone();
        if custom {
            let providers = w.providers.as_ref().ok_or("Muya could not open its model connection.")?;
            let (provider, model) = w.model.split_once('/').ok_or("That is not a model name.")?;
            let grant = providers.grant(provider, model, run, &w.owner).map_err(|r| r.text)?;
            let api = providers.pi_models().get(provider).and_then(|e| e["api"].as_str().map(str::to_string)).unwrap_or_default();
            w.access = Some(ModelAccess::new(grant, providers.proxy().socket(), provider, model, &api));
        }
        let grant = w.access.as_ref().map(|a| a.grant.clone());
        Ok(Prepared { spec: (self.cfg.make_spec)(&w)?, grant })
    }

    /// Counts the changes of the providers; 0 without any.
    fn providers_changed(&self) -> u64 {
        self.cfg.providers.as_ref().map_or(0, |p| p.changes())
    }

    fn pi_home(&self) -> super::pi_setup::PiHome {
        super::pi_setup::PiHome::new(&self.cfg.state_dir.join("pi"))
    }

    fn claude_switch(&self) -> bool {
        self.cfg.providers.as_ref().is_some_and(|p| p.claude_user_sign_in())
    }

    /// `background_agent_models`: what `model` of a start takes, read live. `engine` empty = all of it.
    pub fn agent_models(&self, engine: &str, owner: &str) -> Value {
        let providers = self.cfg.providers.as_ref();
        let hidden = providers.map(|p| p.hidden_env()).unwrap_or_default();
        let default = self.default_model();
        let pi_default = match &default {
            DefaultModel::Custom(name) => format!("{name}, the operator's choice"),
            DefaultModel::ChatGpt => "Pi's own ChatGPT model: leave `model` out".into(),
            DefaultModel::Lost => "none: the operator has to choose a default model".into(),
        };
        let mut all = super::models::answer(engine, self.claude_switch(), &self.pi_home(), &hidden, self.providers_changed(), &pi_default);
        // The operator's providers run with Pi.
        if let Some(providers) = providers.filter(|_| engine != "claude") {
            all["providers"] = providers.agent_list(owner)["providers"].take();
        }
        // From the list just read, so that the two parts never contradict each other.
        if all["pi"]["models"].as_array().is_some_and(Vec::is_empty) {
            let chosen = (!matches!(default, DefaultModel::ChatGpt)).then_some(pi_default.as_str());
            all["pi"] = super::models::without_own_models(&all["providers"], chosen);
        }
        all
    }

    fn default_model(&self) -> DefaultModel {
        self.cfg.providers.as_ref().map_or(DefaultModel::ChatGpt, |p| p.default_model())
    }

    /// Starts the process of an existing record. The caller holds the lock.
    fn launch(&self, g: &mut Inner, id: &str, ready: &Prepared) -> Result<(), String> {
        if g.running.len() >= self.cfg.max_running {
            return Err(format!("{} {NO_ROOM}", self.cfg.max_running));
        }
        let (me, key) = (self.me.clone(), id.to_string());
        let r = g.records.iter_mut().find(|r| r.id == id).ok_or("That agent no longer exists.")?;
        let worker = Worker::start_with(
            ready.spec.as_ref(),
            r.has_history.then_some(r.session_id.as_str()),
            Arc::new(move || {
                if let Some(m) = me.upgrade() {
                    m.sync(&key);
                }
            }),
        )?;
        let spent = r.tokens;
        r.pid = Some(worker.pid());
        super::lineage::Origin::note(&mut g.origin, worker.pid(), &origin_file(&self.cfg.file));
        apply(r, &worker.snapshot(), spent);
        let access = ready.grant.clone().map(Access);
        self.waits.begin(id);
        g.running.insert(id.into(), Running { access, before: None, spent, worker, idle_since: None, asked: false, ask_since: None, turn: 0, calls: Default::default(), given: r.tools.clone(), failed: None, restart_error: None });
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
        let chosen = self.roles.choose(like, q.engine.trim(), model, &self.default_model(), &self.cfg.ready)?;
        let (model, note) = (chosen.model.as_str(), chosen.note);
        let files = role.map(|r| r.files).or(q.seat.as_ref().map(|s| s.files)).unwrap_or_default();
        let permission = if files == Files::Read { Permission::Auto } else { permission };
        let defaults = q.tools.is_none().then(|| self.cfg.providers.as_ref().and_then(|p| p.default_tools())).flatten();
        // A member that must not change anything gets no entry of its run.
        let limited = !q.secrets.is_empty() || (files != Files::Read && q.seat.as_ref().is_some_and(|s| s.limited));
        let attached = super::tools::resolve(q.tools.as_deref(), defaults.as_deref(), !q.secrets.is_empty() || q.seat.as_ref().is_some_and(|s| s.limited), files)?;
        let tools = attached.tools.clone();
        let entries = self.may_hand(who, &q.secrets, files)?;
        if limited {
            super::tools::beside_list(&tools)?;
        }
        let engine = match chosen.engine.as_str() {
            "" | "claude" => "claude",
            "pi" => "pi",
            _ => return Err("The engine is claude or pi.".into()),
        };
        // Only a model the caller named: a role's saved one is the operator's.
        let named = !model.is_empty() && !model.starts_with("muya-") && !q.model.trim().is_empty();
        if named && engine == "pi" {
            let pi = self.pi_home();
            let hidden = self.cfg.providers.as_ref().map(|p| p.hidden_env()).unwrap_or_default();
            if let Some(why) = pi.installed().then(|| super::models::pi_refusal(&pi, &hidden, self.providers_changed(), model)).flatten() {
                return Err(why);
            }
        }
        if !Path::new(q.cwd.trim()).is_absolute() {
            return Err("Give the folder as a full path.".into());
        }
        let cwd = std::fs::canonicalize(q.cwd.trim()).ok().filter(|p| p.is_dir()).ok_or("That folder does not exist.")?;
        let cwd = cwd.to_string_lossy().into_owned();
        let id = new_id();
        let wanted = Wanted { engine: engine.into(), cwd: cwd.clone(), model: model.into(), project_rules: q.project_rules, permission, files, tools: true, owner: self.works_for(who, q.seat.as_ref()), ..Default::default() };
        let ready = self.prepare(&id, self.with_role(role, q.seat.as_ref(), &tools, wanted))?;
        // Before its process can ask for anything.
        let handing = Handing(self, id.clone());
        if !entries.is_empty() {
            self.handed()?.give(&agent_key(&id), entries)?;
        }
        let unlisted = (named && engine == "claude" && q.seat.is_none()).then(|| (self.cfg.unlisted)(self.claude_switch(), model)).flatten();
        let note = [note, unlisted.unwrap_or_default()].into_iter().filter(|n| !n.is_empty()).collect::<Vec<_>>().join(" ");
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
            let (tool_asks, refused_groups) = tool_requests::asked_before(&g.records, q.seat.as_ref(), role.map_or("", |r| r.id));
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
                by_default: if defaults.is_some() { tools.clone() } else { vec![] },
                tools,
                used_servers: vec![],
                tool_asks,
                refused_groups,
                requested_groups: vec![],
                no_tools: q.seat.as_ref().map_or_else(|| q.tools.as_ref().is_some_and(Vec::is_empty), |s| s.no_tools),
                limited,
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
            if let Err(e) = self.launch(&mut g, &id, &ready) {
                g.records.retain(|r| r.id != id);
                return Err(e);
            }
            while g.records.len() > MAX_RECORDS {
                let old = |crew: bool| g.records.iter().position(|r| !g.running.contains_key(&r.id) && (!crew || r.seat.is_some()));
                // Those of crews first: their results are in the run.
                let Some(i) = old(true).or_else(|| old(false)) else { break };
                self.waits.begin(&g.records.remove(i).id);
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
        std::mem::forget(handing);
        let mut view = self.view(who, &id)?;
        view["attached"] = json!(attached);
        Ok(view)
    }

    fn handed(&self) -> Result<&super::handed::Handed, String> {
        self.cfg.providers.as_ref().map(|p| p.handed()).ok_or_else(|| "Password Store entries cannot be handed on here.".into())
    }

    /// The entries behind `secrets`, if `who` may hand them to an agent with these rights.
    fn may_hand(&self, who: Who, secrets: &[String], files: Files) -> Result<Vec<super::handed::Entry>, String> {
        if secrets.is_empty() {
            return Ok(vec![]);
        }
        if matches!(who, Who::Operator) {
            return Err("FORBIDDEN: only a session in a Muya tab can hand on Password Store entries.".into());
        }
        if files == Files::Read {
            return Err("This agent must not change anything, so it cannot be given Password Store entries.".into());
        }
        self.handed()?.resolve(secrets)
    }

    /// The session an agent works for; a member of a crew works for whoever started the run.
    fn works_for(&self, who: Who, seat: Option<&Seat>) -> String {
        match (seat, who) {
            (Some(s), _) => seat_owner(s),
            (None, Who::Agent(s)) => s.into(),
            (None, Who::Operator) => String::new(),
        }
    }

    /// Hands more entries to an agent. One that had none gets the tools for it, so it is closed here like in `attach`.
    pub fn hand(&self, who: Who, target: &str, secrets: &[String]) -> Result<(), String> {
        let (id, files) = {
            let g = self.lock();
            let id = self.find(&g, who, target)?;
            let r = g.records.iter().find(|r| r.id == id).ok_or("That agent no longer exists.")?;
            (id.clone(), r.files)
        };
        let entries = self.may_hand(who, secrets, files)?;
        {
            let mut g = self.lock();
            let r = g.records.iter().find(|r| r.id == id).ok_or("That agent no longer exists.")?;
            let had_none = !r.limited;
            // An agent with a list of entries has only tools that somebody chose for it.
            let kept: Vec<String> = r.tools.iter().filter(|t| !r.by_default.contains(t)).cloned().collect();
            if had_none {
                super::tools::beside_list(&kept)?;
                if g.running.get(&id).is_some_and(|r| !r.worker.is_ending() && r.worker.snapshot().state != State::Idle) {
                    return Err("It is still working. Wait until it is idle, or stop it, and hand it the entries then.".into());
                }
            }
            // First, so that a refusal changes nothing.
            self.handed()?.give(&agent_key(&id), entries)?;
            if had_none {
                if let Some(run) = g.running.get_mut(&id).filter(|r| !r.worker.is_ending()) {
                    run.close();
                }
                g.records.iter_mut().filter(|r| r.id == id).for_each(|r| (r.limited, r.tools, r.by_default) = (true, kept.clone(), vec![]));
                self.save(&g)?;
            }
        }
        self.sync(&id);
        (self.changed)();
        Ok(())
    }

    fn with_role(&self, role: Option<&roles::Role>, seat: Option<&Seat>, tools: &[String], mut w: Wanted) -> Wanted {
        if let Some(r) = role {
            w.role_text = self.roles.text(r);
            w.thinking = if r.strong { "high" } else { "medium" }.into();
        }
        if let Some(s) = seat {
            w.role_text = format!("{}\n\n{}", w.role_text, s.text).trim().into();
        }
        let how = super::tools::guide(tools, w.files);
        w.role_text = format!("{}\n\n{how}", w.role_text).trim().into();
        w
    }

    /// Attaches more of Muya's tools. The engines read their tools when they start, so an idle agent is closed here and
    /// opened again, with its conversation, by the next message.
    pub fn attach(&self, who: Who, target: &str, tools: &[String]) -> Result<(), String> {
        let id = {
            let mut g = self.lock();
            let id = self.find(&g, who, target)?;
            let r = g.records.iter().find(|r| r.id == id).ok_or("That agent no longer exists.")?;
            if g.restarts.contains_key(&id) {
                return Err("The agent is restarting with new tools.".into());
            }
            let mut all = r.tools.clone();
            all.extend(tools.iter().cloned());
            let all = super::tools::check(&all, r.files)?;
            if r.limited {
                super::tools::beside_list(&all)?;
            }
            let named = super::tools::check(tools, r.files)?;
            let chosen = |r: &mut Record| r.by_default.retain(|t| !named.contains(t));
            if all == r.tools {
                g.records.iter_mut().filter(|r| r.id == id).for_each(chosen);
                return self.save(&g);
            }
            if let Some(run) = g.running.get_mut(&id).filter(|r| !r.worker.is_ending()) {
                if run.worker.snapshot().state != State::Idle {
                    return Err("It is still working. Wait until it is idle, or stop it, and attach the tools then.".into());
                }
                run.close();
            }
            g.records.iter_mut().filter(|r| r.id == id).for_each(|r| { r.tools = all.clone(); chosen(r) });
            self.save(&g)?;
            id
        };
        self.sync(&id);
        (self.changed)();
        Ok(())
    }

    /// The agent that `pid` belongs to. A process that was cut loose from its parents and may stem from an agent counts as an
    /// agent with nothing attached, and so does one that has ended before it could be looked at. (An agent that is not sandboxed can
    /// still have launchd or another app start something.)
    pub fn guest(&self, pid: i32) -> Option<super::tools::Guest> {
        if pid <= 1 {
            return None;
        }
        let nobody = || super::tools::Guest { id: String::new(), pid, cwd: String::new(), files: Files::Read, given: vec![], name: String::new(), owner: String::new(), list: None };
        let chain = super::lineage::whole_chain(pid);
        let Some(mut chain) = chain else { return Some(nobody()) };
        let Some(origin) = self.lock().origin.clone() else {
            // None was started since this daemon began, but one may have been left behind by the daemon before it.
            return super::lineage::marked(&chain).then(nobody);
        };
        // SAFETY: plain getsid(2).
        chain.push(unsafe { libc::getsid(pid) });
        let g = self.lock();
        let stems = || chain.iter().filter_map(|p| super::lineage::number(*p)).find_map(|n| g.children.iter().find(|c| c.number == n)).map(|c| (c.agent.clone(), c.run));
        let by_child = || stems().map(|(id, run)| g.running.get_key_value(&id).filter(|(_, r)| run.is_some() && super::lineage::number(r.worker.pid()) == run).ok_or(()));
        let (id, run) = match g.running.iter().find(|(_, r)| chain.contains(&r.worker.pid())).map(Ok).or_else(by_child) {
            Some(Ok(found)) if !found.1.worker.is_ending() && super::lineage::number(found.1.worker.pid()).is_some() => found,
            // Its agent has ended since, or is about to.
            Some(_) => return Some(nobody()),
            None => {
                drop(g);
                chain.pop();
                return (super::lineage::marked(&chain) || super::lineage::cut_loose(&chain, &origin)).then(nobody);
            }
        };
        let Some(r) = g.records.iter().find(|r| r.id == *id) else { return Some(nobody()) };
        Some(super::tools::Guest { id: id.clone(), pid: run.worker.pid(), cwd: r.cwd.clone(), files: r.files, given: run.given.clone(), name: r.name.clone(), owner: owner_of(r), list: r.limited.then(|| list_of(r)) })
    }

    /// Called by the broker, never from an agent's audit report.
    pub(crate) fn used_server(&self, id: &str, server: &str) {
        if id.is_empty() {
            return;
        }
        {
            let mut g = self.lock();
            let Some(r) = g.records.iter_mut().find(|r| r.id == id) else { return };
            if r.used_servers.len() >= 16 || r.used_servers.iter().any(|s| s == server) {
                return;
            }
            r.used_servers.push(server.into());
            let _ = self.save(&g);
        }
        (self.changed)();
    }

    /// Starts a program for the caller `pid`. One of an agent stays that agent's: what it asks for is held to the same
    /// tools and entries, although this process is its parent. `spawn` is told whether it is for an agent.
    pub fn spawn_for<C>(&self, pid: i32, spawn: impl FnOnce(bool) -> std::io::Result<C>, pid_of: impl Fn(&C) -> Option<u32>) -> std::io::Result<C> {
        let Some(agent) = self.guest(pid) else { return spawn(false) };
        // Under the lock, so that `guest` cannot answer for it before it is noted.
        let mut g = self.lock();
        room_for_child(&mut g.children)?;
        let child = spawn(true)?;
        if let Some((pid, number)) = pid_of(&child).and_then(|p| Some((p as i32, super::lineage::number(p as i32)?))) {
            g.children.push(Child { pid, number, agent: agent.id, run: super::lineage::number(agent.pid) });
        }
        Ok(child)
    }

    /// Set once by the daemon, after both exist.
    pub fn set_tester(&self, tester: Arc<super::provider_test::Tester>) {
        let _ = self.tester.set(tester);
    }

    pub fn tester(&self) -> Option<Arc<super::provider_test::Tester>> {
        self.tester.get().cloned()
    }

    pub fn providers(&self) -> Option<&Arc<Providers>> {
        self.cfg.providers.as_ref()
    }

    pub fn engine(&self, engine: &str) -> Ready {
        (self.cfg.ready)(engine)
    }

    /// No engine that could take this has anything left of its plan, though one is there.
    pub fn is_full(&self, role: &str, engine: &str, model: &str) -> bool {
        // A model of the operator's providers uses neither plan.
        let like = roles::find(role).or_else(|_| roles::find("worker")).ok();
        if self.roles.choose(like, engine, model, &self.default_model(), &self.cfg.ready).is_ok_and(|s| s.model.starts_with("muya-")) {
            return false;
        }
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
        self.send_inner(who, target, text, None)
    }

    fn send_inner(&self, who: Who, target: &str, text: &str, ticket: Option<&str>) -> Result<(), String> {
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
        let (mut ready, mut opened): (Option<Prepared>, bool) = (None, false);
        loop {
            let wanted = {
                let mut guard = self.lock();
                let g = &mut *guard;
                let id = self.find(g, who, target)?;
                if g.restarts.get(&id).map(|r| r.id.as_str()) != ticket {
                    return Err("The restart was stopped or the agent is still restarting.".into());
                }
                if !g.running.contains_key(&id) {
                    if let Some(s) = &ready {
                        if std::mem::replace(&mut opened, true) {
                            let why = g.records.iter().find(|r| r.id == id).and_then(|r| r.error.clone());
                            return Err(why.unwrap_or_else(|| "The agent closed again right away.".into()));
                        }
                        if ticket.is_some() && !g.records.iter().any(|r| r.id == id && r.has_history) {
                            return Err("The engine did not save the conversation; Muya did not start a new one.".into());
                        }
                        self.launch(g, &id, s)?;
                        if ticket.is_some() {
                            self.save(g)?;
                        }
                    }
                }
                if let Some(r) = g.running.get_mut(&id) {
                    // Without access every answer would be a refusal: a new process gets a new grant, or the reason why not.
                    if r.access.as_ref().is_some_and(|a| a.0.ended()) && r.worker.snapshot().state == State::Idle {
                        r.close();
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
                        if ticket.is_some() {
                            g.restarts.remove(&id);
                        }
                        self.waits.begin(&id);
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
                        let w = Wanted { engine: r.engine.clone(), cwd: r.cwd.clone(), model: r.model.clone(), project_rules: r.project_rules, permission: r.permission, files: r.files, tools: true, owner: owner_of(r), ..Default::default() };
                        Some((id.clone(), self.with_role(roles::find(&r.role).ok(), r.seat.as_ref(), &r.tools, w)))
                    }
                }
            };
            if let Some((id, w)) = wanted {
                ready = Some(self.prepare(&id, w)?);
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
            let restarting = g.restarts.remove(&id).is_some();
            if close || restarting {
                g.running.get_mut(&id).into_iter().for_each(Running::close);
            }
            // Cancel the question under the same lock as its approval, even if the worker already went idle.
            let asked_for_tools = g.tool_requests.remove(&id).is_some();
            // Under the same lock as `send_held`, so that a held call is either sent before the stop or never.
            self.waits.cancel(&id);
            match g.running.get(&id) {
                _ if close || restarting => {},
                Some(r) if r.worker.snapshot().state != State::Idle => r.worker.stop()?,
                _ if asked_for_tools => {},
                _ => return Err("The agent is not working right now.".into()),
            }
            if let Some(r) = g.running.get_mut(&id) {
                r.turn += 1;
            }
            let no_worker = !g.running.contains_key(&id);
            if let Some(r) = g.records.iter_mut().find(|r| r.id == id) {
                r.halted = true;
                if restarting && no_worker {
                    r.state = State::Closed;
                }
            }
            let _ = self.save(&g);
            id
        };
        if close {
            let _ = self.handed().map(|h| h.end(&agent_key(&id)));
        }
        self.sync(&id);
        (self.changed)();
        Ok(())
    }

    /// A call of `id` waits for the store; None when nobody is there to take its result. `before`: the turn and the wait of
    /// a call that was repeated and refused again.
    pub(crate) fn hold(&self, id: &str, before: Option<(u64, &Held)>) -> Option<(u64, Held)> {
        let out = {
            let g = self.lock();
            // A process that outlived the turn has nobody who reads its answer.
            let turn = g.running.get(id).filter(|r| !r.worker.is_ending() && r.failed.is_none() && r.worker.snapshot().state != State::Idle)?.turn;
            let halted = g.records.iter().find(|r| r.id == id)?.halted;
            if halted || before.is_some_and(|(t, _)| t != turn) {
                return None;
            }
            (turn, self.waits.hold(id, before.map(|(_, h)| h))?)
        };
        (self.changed)();
        Some(out)
    }

    /// The one repeat of a held call, if its turn still goes on.
    pub(crate) fn send_held(&self, id: &str, turn: u64, held: &Held) -> bool {
        let sent = {
            let g = self.lock();
            g.running.get(id).is_some_and(|r| !r.worker.is_ending() && r.turn == turn) && held.send()
        };
        (self.changed)();
        sent
    }

    /// The store stayed locked for too long: the agent ends as failed with that reason.
    pub(crate) fn give_up_store(&self, id: &str) {
        {
            let mut g = self.lock();
            let Some(run) = g.running.get_mut(id) else { return };
            run.failed = Some(waits::STAYED_LOCKED);
            self.waits.give_up(id, waits::STAYED_LOCKED);
            run.close();
        }
        self.sync(id);
    }

    /// Something changed in a wait that no worker reports.
    pub(crate) fn wait_ended(&self) {
        (self.changed)();
    }

    /// Whether the operator is to be told now; the number of agents that wait.
    pub(crate) fn tell_waiting(&self) -> Option<usize> {
        self.waits.tell().then(|| self.waits.store_count())
    }

    /// The store was unlocked: the next wait is told again.
    pub fn store_unlocked(&self) {
        self.waits.unlocked();
    }

    /// The agents with a call that waits.
    pub fn waiting(&self) -> std::collections::HashSet<String> {
        let g = self.lock();
        let mut waiting = self.waits.agents();
        waiting.extend(g.restarts.keys().cloned());
        waiting
    }

    /// Why a wait expired, if the agent has not been given anything new to do since.
    pub(super) fn wait_expired(&self, id: &str) -> Option<&'static str> {
        self.waits.gave_up(id)
    }

    /// Tests shorten the 50 minutes.
    pub fn set_store_wait(&self, limit: Duration) {
        self.waits.set_limit(limit);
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
            self.waits.begin(id);
            self.save(&g)?;
        }
        let _ = self.handed().map(|h| h.end(&agent_key(id)));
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

    fn view_of(&self, g: &Inner, r: &Record, who: Who) -> Value {
        let mut v = serde_json::to_value(r).unwrap_or_default();
        if let Some(o) = v.as_object_mut() {
            for k in ["pid", "notify", "noticeDue", "ownerTab"] {
                o.remove(k);
            }
            o.insert("task".into(), json!(r.task));
            if r.limited {
                o.insert("secrets".into(), json!(self.handed().ok().and_then(|h| h.labels(&list_of(r))).unwrap_or_default()));
            }
            if let Some(run) = g.running.get(&r.id) {
                let s = run.worker.snapshot();
                o.insert("asks".into(), json!(s.asks));
                o.insert("unread".into(), json!(s.unread));
                o.insert("keySource".into(), json!(s.key_source));
            }
            if matches!(who, Who::Operator) {
                if !r.requested_groups.is_empty() {
                    o.insert("shownTools".into(), json!(r.shown_tools()));
                }
                if let Some(p) = g.tool_requests.get(&r.id).filter(|p| p.open()) {
                    o.insert("toolRequest".into(), json!(p.card));
                }
            }
            // Laid over what the engine says, so that no event of the engine clears it.
            if r.state != State::Failed {
                if g.restarts.contains_key(&r.id) {
                    o.insert("state".into(), json!("restarting"));
                } else if let Some(w) = self.waits.shown(&r.id) {
                    o.insert("state".into(), json!(State::Waiting));
                    let run = g.running.get(&r.id);
                    let engine = run.map_or(0, |r| r.worker.snapshot().asks.len());
                    let kind = if w.tools { "tools" } else { "store" };
                    let (kind, since) = match run.and_then(|r| r.ask_since).filter(|_| engine > 0) {
                        Some(ms) if ms <= w.since_ms => ("engine", ms),
                        _ => (kind, w.since_ms),
                    };
                    o.insert("waitsFor".into(), json!({"kind": kind, "sinceMs": since, "more": w.more + engine}));
                }
            }
        }
        v
    }

    pub fn view(&self, who: Who, target: &str) -> Result<Value, String> {
        let g = self.lock();
        let id = self.find(&g, who, target)?;
        g.records.iter().find(|r| r.id == id).map(|r| self.view_of(&g, r, who)).ok_or_else(|| "That agent no longer exists.".into())
    }

    /// Newest first.
    pub fn list(&self, who: Who) -> Vec<Value> {
        let g = self.lock();
        g.records.iter().rev().filter(|r| matches!(who, Who::Operator) || matches!(who, Who::Agent(s) if s == r.owner)).map(|r| self.view_of(&g, r, who)).collect()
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
            let op = v["op"].as_str().unwrap_or_default();
            // Without this an agent is looked for that is called "", which points the caller the wrong way.
            if matches!(op, "send_to_background_agent" | "stop_background_agent") && target.trim().is_empty() {
                return Err("`target` is missing: give the name or id of the background agent.".into());
            }
            match op {
                "start_background_agent" => {
                    let mut q: StartReq = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
                    q.owner_tab = tab.clone();
                    let notify = q.notify != Some(false) && tab.is_some();
                    let agent = self.start(who, q)?;
                    let mut out = json!({"attached": agent["attached"], "agent": agent, "notify": notify});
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
                        let stopped = !matches!(a["state"].as_str(), Some("starting" | "working" | "restarting"));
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
                    let secrets: Option<Vec<String>> = serde_json::from_value(v["secrets"].clone()).map_err(|_| "`secrets` must be a list of names.")?;
                    let secrets = secrets.unwrap_or_default();
                    let text = v["text"].as_str().unwrap_or_default();
                    // A name can stop being clear once the agent is closed to get its tools.
                    let id = self.find(&self.lock(), who, target)?;
                    let target = id.as_str();
                    if !tools.is_empty() && !text.trim().is_empty() {
                        self.attach(who, target, &tools)?;
                    }
                    if !secrets.is_empty() && !text.trim().is_empty() {
                        self.hand(who, target, &secrets)?;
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

/// The session an agent works for.
fn owner_of(r: &Record) -> String {
    r.seat.as_ref().map_or_else(|| r.owner.clone(), seat_owner)
}

/// An empty owner is the operator, so one that is not known must be somebody else.
fn seat_owner(s: &Seat) -> String {
    s.owner.clone().unwrap_or_else(|| "unknown".into())
}

/// Whose list of handed entries counts for an agent.
fn list_of(r: &Record) -> String {
    match &r.seat {
        Some(s) => run_key(&s.run),
        None => agent_key(&r.id),
    }
}

/// Takes the entries back when a start does not succeed.
struct Handing<'a>(&'a Manager, String);

impl Drop for Handing<'_> {
    fn drop(&mut self) {
        let _ = self.0.handed().map(|h| h.end(&agent_key(&self.1)));
    }
}

impl Running {
    /// Its access ends now, not when the process has gone.
    fn close(&mut self) {
        self.access = None;
        self.worker.close();
    }
}

/// The agents that use a provider, for its removal and its edits.
struct Users(Weak<Manager>);

impl Users {
    fn of(g: &Inner, provider: &str) -> Vec<(String, String)> {
        let prefix = format!("{provider}/");
        g.records.iter().filter(|r| g.running.contains_key(&r.id) && r.model.starts_with(&prefix)).map(|r| (r.id.clone(), r.name.clone())).collect()
    }
}

impl Runs for Users {
    fn using(&self, provider: &str) -> Vec<String> {
        let Some(m) = self.0.upgrade() else { return vec![] };
        let g = m.lock();
        Self::of(&g, provider).into_iter().map(|(_, name)| name).collect()
    }

    fn close(&self, provider: &str) {
        let Some(m) = self.0.upgrade() else { return };
        let ids: Vec<String> = {
            let mut g = m.lock();
            let ids: Vec<String> = Self::of(&g, provider).into_iter().map(|(id, _)| id).collect();
            for id in &ids {
                g.running.get_mut(id).into_iter().for_each(Running::close);
            }
            ids
        };
        ids.iter().for_each(|id| m.sync(id));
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

fn ready(engine: &str, pi: &super::pi_setup::PiHome, claude_user_sign_in: bool) -> Ready {
    let there = if engine == "pi" { pi.signed_in() && pi.command().is_ok() } else { super::claude::connection_with(claude_user_sign_in)["signedIn"] == true };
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

#[cfg(test)]
mod seat_tests {
    use super::*;

    fn request_record() -> Record {
        serde_json::from_value(json!({
            "id": "one", "name": "Planner", "engine": "claude", "model": "", "cwd": "/example",
            "projectRules": false, "owner": "", "sessionId": "conversation", "hasHistory": true,
            "createdMs": 0, "changedMs": 0, "state": "working", "lastReply": ""
        })).unwrap()
    }

    #[test]
    fn reach6_refusal_is_final_and_only_three_requests_are_allowed() {
        let mut r = request_record();
        for group in ["all", "bridge", "ssh_run", "misc"] {
            assert!(r.check_request(group).is_err(), "{group}");
        }
        r.refused_groups.push("ssh".into());
        assert!(r.check_request("ssh").is_err());
        r.tool_asks = 2;
        assert!(r.check_request("mcp").is_ok());
        r.tool_asks = 3;
        assert!(r.check_request("mcp").is_err());
    }

    #[test]
    fn reach6_requests_keep_the_handed_list_guard() {
        let mut r = request_record();
        r.limited = true;
        for group in ["secrets", "sessions", "schedules"] {
            assert!(r.check_request(group).is_err(), "{group}");
        }
        assert!(r.check_request("mcp").is_ok());
    }

    #[test]
    fn reach6_only_chosen_safe_defaults_skip_the_question() {
        let mut r = request_record();
        let defaults = ["mcp", "ssh"].map(String::from);
        assert!(r.default_request(&defaults, "mcp"));
        assert!(!r.default_request(&defaults, "ssh") && !r.default_request(&defaults, "skills"));
        r.seat = Some(Seat { tool_defaults: Some(vec!["skills".into()]), ..Default::default() });
        assert!(!r.default_request(&defaults, "mcp") && r.default_request(&defaults, "skills"));
        r.seat = None;
        r.no_tools = true;
        assert!(!r.default_request(&defaults, "mcp"));
        r.no_tools = false;
        r.limited = true;
        assert!(!r.default_request(&defaults, "mcp"));
    }

    #[test]
    fn reach6_people_see_the_name_of_an_attached_group() {
        let mut r = request_record();
        r.tools = vec!["mcp".into()];
        r.grant_request("schedules", false);
        assert!(r.tools.iter().any(|t| t == "schedules_list"), "the exact names are saved");
        assert_eq!(r.shown_tools(), ["mcp", "schedules"]);
    }

    #[test]
    fn reach6_a_new_try_of_a_member_has_no_new_requests() {
        let mut r = request_record();
        let seat = Seat { run: "run".into(), text: "Build it".into(), ..Default::default() };
        r.seat = Some(seat.clone());
        (r.tool_asks, r.refused_groups) = (2, vec!["ssh".into()]);
        let before = |s: &Seat| tool_requests::asked_before(std::slice::from_ref(&r), Some(s), "");
        assert_eq!(before(&seat), (2, vec!["ssh".into()]));
        assert_eq!(before(&Seat { run: "other".into(), ..seat.clone() }), (0, vec![]));
        assert_eq!(before(&Seat { text: "Check it".into(), ..seat }), (0, vec![]));
    }

    #[test]
    fn reach6_request_grants_no_server_changing_tool() {
        let mut r = request_record();
        r.grant_request("ssh", false);
        let given = r.tools;
        let guest = super::super::tools::Guest { id: r.id, pid: 2, cwd: r.cwd, files: r.files, given, name: r.name, owner: r.owner, list: None };
        for tool in ["add_server", "update_server", "remove_server", "gw.mcp_add", "gw.mcp_update", "gw.mcp_remove"] {
            assert!(guest.allows(tool, || true).is_err(), "{tool}");
        }
        assert!(guest.allows("run", || true).is_ok());
    }

    #[test]
    fn a_running_program_of_an_agent_is_never_forgotten() {
        let me = std::process::id() as i32;
        let number = super::super::lineage::number(me).unwrap();
        let running = || Child { pid: me, number, agent: "a".into(), run: None };
        // The same pid with another number is a program that has ended.
        let mut all: Vec<Child> = (1..MAX_CHILDREN as u64 + 9).map(|n| Child { pid: me, number: number + n, agent: "b".into(), run: None }).collect();
        all.insert(0, running());
        room_for_child(&mut all).unwrap();
        assert!(all.len() == 1 && all[0].agent == "a");
        all.extend((1..MAX_CHILDREN).map(|_| running()));
        assert!(room_for_child(&mut all).is_err() && all.len() == MAX_CHILDREN);
    }

    #[test]
    fn reach3_server_use_is_unique_bounded_and_persisted() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config::standard(dir.path());
        std::fs::write(&cfg.file, json!([{
            "id": "one", "name": "test", "engine": "claude", "model": "", "cwd": dir.path(),
            "projectRules": false, "owner": "", "sessionId": "", "hasHistory": false,
            "createdMs": 0, "changedMs": 0, "state": "closed", "lastReply": ""
        }]).to_string()).unwrap();
        let m = Manager::open(cfg, || {});
        assert!(m.view(Who::Operator, "one").unwrap().get("usedServers").is_none());
        for n in 0..20 {
            let name = format!("example-{n}");
            m.used_server("one", &name);
            m.used_server("one", &name);
        }
        drop(m);
        let m = Manager::open(Config::standard(dir.path()), || {});
        let expected = (0..16).map(|n| format!("example-{n}")).collect::<Vec<_>>();
        assert_eq!(m.list(Who::Operator)[0]["usedServers"], json!(expected));
    }

    #[test]
    fn a_member_seated_by_an_older_muya_does_not_count_as_the_operator() {
        let owner = |seat: serde_json::Value| seat_owner(&serde_json::from_value(seat).unwrap());
        assert_eq!(owner(serde_json::json!({"run": "r1", "crew": "Pair"})), "unknown");
        assert_eq!(owner(serde_json::json!({"run": "r1", "owner": ""})), "", "a run of the operator");
        assert_eq!(owner(serde_json::json!({"run": "r1", "owner": "sess-A"})), "sess-A");
    }
}
