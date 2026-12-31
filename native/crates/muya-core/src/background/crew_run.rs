//! Crews at work (docs/prd-agent-crews.md). This program leads a run, not a model: it alone writes the todo, decides what starts, what
//! counts as done, what is tried again and when it is over. Members are ordinary background agents.
//!
//! Lock order: the lock here is never held while the manager is called.

use super::crew::{self, claims, overlap, read_answer, slug, Answer, Crew, Kind, Member, Step};
use super::manager::{Manager, Seat, StartReq, Who};
use super::notice::{Change, Due, Kind as Told, Notice, OwnerTab, Reason};
use super::roles::{self, Files, Ready};
use super::Tokens;
use crate::fsutil::{atomic_write, new_id};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The broker operations agents reach over MCP.
pub const OPS: [&str; 6] = ["list_crews", "save_crew", "run_crew", "read_crew_run", "continue_crew_run", "stop_crew_run"];

const MAX_RUNS: usize = 30;
const MAX_CREWS: usize = 100;
const MAX_WAIT: u64 = 50;
const REPORT_PAGE: usize = 16 * 1024;
const PREVIEW_BYTES: usize = 200;
const MAX_GOAL: usize = 32 * 1024;
/// What a member sees of one earlier result.
const RESULT: usize = 3000;
/// What a member sees of all of them together, well inside the largest message.
const RESULTS: usize = 160_000;
/// How often an agent may give a run that got stuck new tries, before a person has to look.
const MAX_AGAIN: u32 = 3;
/// So often a question is told again; each time wakes a model.
const MAX_REMIND: u32 = 3;
const NO_PLACE: &str = "All places for background agents are taken. It goes on when one is free.";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunState {
    #[default]
    Running,
    /// A plan is used up; it goes on by itself.
    Waiting,
    NeedsYou,
    Done,
    Stopped,
}

impl RunState {
    fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::Waiting)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemState {
    #[default]
    Open,
    Working,
    Done,
    /// No tries left.
    Failed,
    /// It asked something.
    Blocked,
}

/// One line of the todo.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Item {
    #[serde(flatten)]
    pub step: Step,
    pub state: ItemState,
    pub tries: u32,
    /// Why it is open again, failed, or what it asks.
    pub reason: String,
    pub summary: String,
    pub proof: Vec<String>,
    /// The background agent that has it, or had it last.
    pub agent: String,
    pub started_ms: u64,
    /// The order in which reports arrived, not the order in which the steps started.
    finished_order: u32,
    /// Files of the work that changed while a check looked at them.
    pub touched: Vec<String>,
    /// Of `agent`, already counted in the run.
    seen: Tokens,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Run {
    pub id: String,
    /// As it was at the start: a later change does not touch a run.
    pub crew: Crew,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    attached: BTreeMap<String, super::tools::Attached>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_defaults: Option<Vec<String>>,
    pub goal: String,
    pub cwd: String,
    pub project_rules: bool,
    /// The session that started it; empty = the operator.
    pub owner: String,
    pub state: RunState,
    pub note: String,
    pub items: Vec<Item>,
    pub turns: u32,
    pub tokens: Tokens,
    pub created_ms: u64,
    pub ended_ms: u64,
    /// While a plan is used up: since when, and when to try next.
    waiting_ms: u64,
    next_ms: u64,
    /// How often an agent gave it new tries since the operator last did.
    again: u32,
    /// The crew this run may replace with the one it writes.
    replaces: String,
    /// Where its owner is told. Runs of older versions have none and tell nobody.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_tab: Option<OwnerTab>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice_due: Option<Due>,
    /// When its owner was last to hear of the question that is open, and how often again since.
    asked_ms: u64,
    reminded: u32,
    /// It was given Password Store entries; the list itself is in memory only (`handed`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub limited: bool,
}

/// A crew that was added.
#[derive(Clone, Serialize, Deserialize)]
struct Kept {
    /// The session that wrote it; empty = the operator.
    by: String,
    crew: Crew,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RunReq {
    pub name: String,
    pub goal: String,
    pub cwd: String,
    /// Only these steps; empty = all.
    pub only: Vec<String>,
    pub project_rules: bool,
    /// An explicit choice for every member of this run.
    pub tools: Option<Vec<String>>,
    /// Names of Password Store entries that members who may change something can use.
    pub secrets: Vec<String>,
    /// Only Muya itself knows it.
    #[serde(skip)]
    pub owner_tab: Option<OwnerTab>,
}

pub struct Config {
    pub dir: PathBuf,
    pub every: Duration,
    /// How long to wait after a plan limit.
    pub again: Duration,
    /// How long to wait for a used-up plan at most.
    pub longest: Duration,
    /// What `limits.minutes` counts.
    pub minute: Duration,
    /// A question that nobody answers is told to the owner again after this long.
    pub remind: Duration,
    /// Started while a run works, so that the Mac does not go to sleep over it.
    pub awake: Option<PathBuf>,
}

impl Config {
    pub fn standard(dir: &Path) -> Self {
        Self { dir: dir.into(), every: Duration::from_millis(500), again: Duration::from_secs(120), longest: Duration::from_secs(24 * 3600), minute: Duration::from_secs(60), remind: Duration::from_secs(3600), awake: Some("/usr/bin/caffeinate".into()) }
    }
}

#[derive(Default)]
struct Inner {
    crews: Vec<Kept>,
    runs: Vec<Run>,
    /// Agents that were told to go, and what they may still change until they are gone.
    leaving: Vec<(String, Vec<PathBuf>)>,
    /// The last look, on the wall clock and on the one that stops while the Mac sleeps.
    looked: Option<(u64, Instant)>,
}

/// How long the Mac slept, if the clocks differ by more than a hiccup.
fn asleep(wall_ms: u64, awake: Duration) -> u64 {
    Some(wall_ms.saturating_sub(awake.as_millis() as u64)).filter(|ms| *ms > 5000).unwrap_or(0)
}

pub struct Crews {
    cfg: Config,
    agents: Arc<Manager>,
    changed: Box<dyn Fn() + Send + Sync>,
    inner: Mutex<Inner>,
    wake: Condvar,
    awake: Mutex<Option<Child>>,
    /// What the checks at work found when they began, by run and item.
    found: Mutex<HashMap<(String, String), BTreeMap<String, u64>>>,
    awaited: super::Awaited,
    answers: super::notice::Answers,
    bell: super::notice::Bell,
}

impl Drop for Crews {
    fn drop(&mut self) {
        self.stay_awake(false);
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn first(s: &str, chars: usize) -> String {
    s.trim().chars().take(chars).collect()
}

fn cut(s: &str, max: usize) -> String {
    super::worker::cut(s, max)
}

fn load<T: for<'a> Deserialize<'a>>(file: &Path) -> Vec<T> {
    match std::fs::read(file) {
        Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
            // Never overwrite what could not be read.
            let _ = std::fs::rename(file, file.with_extension("json.unreadable"));
            crate::debuglog::log(&format!("[crews] {} set aside: {e}", file.display()));
            vec![]
        }),
        Err(_) => vec![],
    }
}

/// The engine says that the plan is used up. Such a turn is not a try.
fn is_plan_limit(error: &str) -> bool {
    let e = error.to_lowercase();
    ["usage limit", "session limit", "weekly limit", "hit your limit", "limit reached", "rate limit", "out of extra usage"].iter().any(|w| e.contains(w))
}

impl Run {
    fn item(&mut self, id: &str) -> Option<&mut Item> {
        self.items.iter_mut().find(|i| i.step.id == id)
    }

    /// What each item waits for: its `after`, and with a plan everything it added.
    fn after(&self) -> HashMap<&str, Vec<&str>> {
        self.items
            .iter()
            .map(|i| {
                let mut all: Vec<&str> = vec![];
                for a in &i.step.after {
                    all.push(a);
                    all.extend(self.children(a));
                }
                if let Some((plan, _)) = i.step.id.split_once('.') {
                    all.push(plan);
                }
                (i.step.id.as_str(), all)
            })
            .collect()
    }

    fn children<'a>(&'a self, plan: &'a str) -> impl Iterator<Item = &'a str> {
        self.items.iter().map(|i| i.step.id.as_str()).filter(move |id| id.split_once('.').is_some_and(|(p, _)| p == plan))
    }

    /// The work a check judges.
    fn scope(&self, id: &str) -> Vec<String> {
        let all = crew::before(id, &self.after());
        self.items.iter().filter(|i| i.step.kind == Kind::Work && all.contains(i.step.id.as_str())).map(|i| i.step.id.clone()).collect()
    }

    fn is_ready(&self, item: &Item, after: &HashMap<&str, Vec<&str>>) -> bool {
        // What one check sent back stays as it is while another still looks at it.
        let looked_at = || self.items.iter().any(|c| c.step.kind == Kind::Check && c.state == ItemState::Working && crew::before(&c.step.id, after).contains(item.step.id.as_str()));
        item.state == ItemState::Open && !looked_at() && after[item.step.id.as_str()].iter().all(|a| self.items.iter().any(|i| i.step.id == *a && i.state == ItemState::Done))
    }

    fn changes_files(&self, item: &Item) -> bool {
        self.crew.member(&item.step.member).is_none_or(|m| m.files() == Files::Change)
    }

    /// What an item that works needs for itself: the files it changes, or those a check looks at.
    fn claims(&self, item: &Item) -> Vec<PathBuf> {
        let scope = if item.step.kind == Kind::Check { self.scope(&item.step.id) } else { vec![] };
        if scope.is_empty() {
            return claims(&self.cwd, &item.step.files);
        }
        self.items.iter().filter(|i| scope.contains(&i.step.id)).flat_map(|i| claims(&self.cwd, &i.step.files)).collect()
    }

    /// One more failed try of `id`.
    fn missed(&mut self, id: &str, why: &str) {
        let tries = self.crew.limits.tries;
        let order = self.next_finished_order();
        if let Some(i) = self.item(id) {
            i.state = if i.tries >= tries { ItemState::Failed } else { ItemState::Open };
            i.reason = why.into();
            if i.state == ItemState::Failed { i.finished_order = order; }
        }
    }

    fn next_finished_order(&self) -> u32 {
        self.items.iter().map(|i| i.finished_order).max().unwrap_or(0).saturating_add(1)
    }

    /// Takes an answer that counts. Returns a crew that was written.
    fn take(&mut self, id: &str, a: Answer) -> Option<Box<Crew>> {
        let i = self.item(id)?;
        let result = match a {
            Answer::Blocked(q) => {
                i.state = ItemState::Blocked;
                i.reason = q;
                None
            }
            Answer::NotPassed(why) => {
                i.state = ItemState::Failed;
                i.reason = format!("It did not pass: {why}");
                None
            }
            Answer::Done { summary, proof, todo, failed, crew } => {
                (i.summary, i.proof, i.state) = (summary, proof, ItemState::Done);
                i.reason.clear();
                let at = self.items.iter().position(|x| x.step.id == id).map_or(0, |p| p + 1);
                self.items.splice(at..at, todo.into_iter().map(|step| Item { step, ..Default::default() }));
                if !failed.is_empty() {
                    self.reopen(id, failed);
                } else if self.item(id).is_some_and(|i| i.step.kind == Kind::Check) {
                    // Another check sent some of it back meanwhile: what this one saw will change.
                    let scope = self.scope(id);
                    if self.items.iter().any(|i| scope.contains(&i.step.id) && i.state != ItemState::Done) {
                        self.look_again(id);
                    }
                }
                crew
            }
        };
        let order = self.next_finished_order();
        if let Some(i) = self.item(id) { i.finished_order = order; }
        result
    }

    /// A check found something: those items again, and every check that had seen them.
    fn reopen(&mut self, check: &str, failed: Vec<(String, String)>) {
        let names: Vec<&str> = failed.iter().map(|f| f.0.as_str()).collect();
        let after = self.after();
        let again: HashSet<String> = self.items.iter().filter(|i| i.step.kind == Kind::Check && i.state == ItemState::Done && names.iter().any(|n| crew::before(&i.step.id, &after).contains(n))).map(|i| i.step.id.clone()).collect();
        for i in again {
            self.look_again(&i);
        }
        for (id, why) in failed {
            let why = format!("The check \"{check}\" did not accept it: {why}");
            match self.item(&id) {
                // Another check sent it back already: one more reason, not one more try.
                Some(i) if i.state != ItemState::Done => i.reason = cut(&format!("{}\n{why}", i.reason), 8000),
                _ => self.missed(&id, &why),
            }
        }
    }

    /// Whether what `check` looked at is still what was there before. Files that the last look changed too come from running the checks.
    fn is_as_it_was(&mut self, check: &str, changed: Vec<String>) -> bool {
        let Some(i) = self.item(check) else { return true };
        let known = changed.iter().all(|f| i.touched.contains(f));
        i.touched = changed;
        known
    }

    /// Fresh eyes each time. The rounds of a check are bounded by the tries of what it fails.
    fn look_again(&mut self, check: &str) {
        if let Some(i) = self.item(check) {
            (i.state, i.tries) = (ItemState::Open, 0);
            i.agent.clear();
            i.touched.clear();
        }
    }

    /// Ends the run, or says that it cannot go on alone.
    fn settle(&mut self) {
        if !self.state.is_active() || self.items.iter().any(|i| i.state == ItemState::Working) {
            return;
        }
        let out_of_turns = self.turns >= self.crew.limits.turns;
        let after = self.after();
        let can_go_on = self.items.iter().any(|i| self.is_ready(i, &after));
        let end = if self.items.iter().all(|i| i.state == ItemState::Done) {
            let changed: Vec<&str> = self.items.iter().flat_map(|i| i.touched.iter().map(String::as_str)).collect();
            self.note = if changed.is_empty() { String::new() } else { format!("Changed while it was checked: {}.", changed.join(", ")) };
            RunState::Done
        } else if out_of_turns {
            let left: Vec<&Item> = self.items.iter().filter(|i| i.state != ItemState::Done).collect();
            let why = left.iter().find(|i| !i.reason.is_empty()).map(|i| format!(" Last at \"{}\": {}", i.step.title, cut(&i.reason, 500))).unwrap_or_default();
            self.note = format!("All {} turns of this run are used. Not done: {}.{why}", self.crew.limits.turns, left.iter().map(|i| format!("\"{}\"", i.step.title)).collect::<Vec<_>>().join(", "));
            RunState::NeedsYou
        } else if can_go_on {
            return;
        } else {
            let stuck: Vec<String> = self
                .items
                .iter()
                .filter_map(|i| match i.state {
                    ItemState::Failed => Some(format!("\"{}\" did not succeed after {} {}.", i.step.title, i.tries, if i.tries == 1 { "try" } else { "tries" })),
                    ItemState::Blocked => Some(format!("\"{}\" has a question.", i.step.title)),
                    _ => None,
                })
                .collect();
            self.note = stuck.join(" ");
            RunState::NeedsYou
        };
        self.state = end;
        self.ended_ms = now_ms();
    }

    fn prompt(&self, item: &Item) -> String {
        let s = &item.step;
        let mut p = format!("You are \"{}\" in the crew \"{}\". Others in the crew do the other items; do only yours.\n\nGoal of the run:\n{}\n\nYour item: {} ({})\n{}\n", s.member, self.crew.name, self.goal, s.title, s.id, s.task);
        if !s.done.is_empty() {
            p += if s.kind == Kind::Check { "\nJudge this too. If one of these is not true, put the item that causes it into `failed`:\n" } else { "\nIt is done only when all of this is true:\n" };
            for (n, d) in s.done.iter().enumerate() {
                p += &format!("{}. {d}\n", n + 1);
            }
        }
        if s.kind == Kind::Work {
            p += "\nIf your item and the goal of the run disagree, the goal counts.\n";
        }
        if self.changes_files(item) && s.kind == Kind::Work {
            p += &if s.files.is_empty() { "\nNobody else of the crew changes files while you work.\n".to_string() } else { format!("\nOthers may be working in this folder now. Change only: {}. Do not commit, stash or switch branches.\n", s.files.join(", ")) };
        }
        if s.kind == Kind::Check {
            p += "\nFor each fact from outside, say which tool or file it came from and treat it as not shown if it has no source.\n";
            p += "\nItems to check. Test each condition yourself; the evidence given is a claim. A condition you could test and did not is not met. One about how something was before, which nothing here shows any more, is no reason to fail an item: say so in `summary`. What cannot be tested where you run (no permission, no network, a program that does not start in your shell) is no fault of the work either: put it into `untested` with the reason, never into `failed`, and use it only after you tried.\n";
            let scope = self.scope(&s.id);
            let share = RESULTS / 5 / scope.len().max(1);
            for i in self.items.iter().filter(|i| scope.contains(&i.step.id)) {
                p += &format!("\n[{}] {}\n{}\nConditions:\n- {}\nReported: {}\nEvidence given:\n- {}\n", i.step.id, i.step.title, cut(&i.step.task, RESULT.min(share)), cut(&i.step.done.join("\n- "), share * 2), cut(&i.summary, RESULT.min(share)), cut(&i.proof.join("\n- "), RESULT.min(share)));
            }
        } else {
            let after = self.after();
            let share = RESULTS / after[s.id.as_str()].len().max(1);
            for i in self.items.iter().filter(|i| i.state == ItemState::Done && after[s.id.as_str()].contains(&i.step.id.as_str())) {
                p += &format!("\nResult of \"{}\" ({}):\n{}\n", i.step.title, i.step.member, cut(&i.summary, RESULT.min(share)));
            }
        }
        if s.kind == Kind::Plan {
            p += "\nWho can do items:\n";
            let judges: HashSet<&str> = self.crew.steps.iter().filter(|x| x.kind == Kind::Check).map(|x| x.member.as_str()).collect();
            for m in self.crew.members.iter().filter(|m| !judges.contains(m.id.as_str()) && m.id != s.member) {
                p += &format!("- {}: {} {}\n", m.id, super::roles::find(&m.role).map_or("", |r| r.description), cut(&m.does, 300));
            }
            p += "\nEach item in `todo` needs: \"id\" (lowercase letters, digits, dashes), \"title\", \"member\", \"task\" (complete: whoever does it sees only that, the goal and the results of the items in `after`), \"done\" (conditions that whoever checks later can settle by looking at the result; not how things were before, such as \"b.txt is unchanged\"), \"after\" (ids of your items it needs, [] if none), \"files\" (every path it changes, relative to the folder; [] if you cannot tell, and then it runs alone). Two items that change the same file cannot run together.\n";
        }
        if !item.reason.is_empty() {
            p += &format!("\nThis is try {} of {}. The one before did not count:\n{}\nLook at what is already there before you go on.\n", item.tries, self.crew.limits.tries, item.reason);
        }
        p + &self.form(item)
    }

    /// The block an answer must end with.
    fn form(&self, item: &Item) -> String {
        let s = &item.step;
        let extra = match s.kind {
            Kind::Plan => r#", "todo": [{"id": "", "title": "", "member": "", "task": "", "done": [""], "after": [], "files": []}]"#,
            Kind::Check if !self.scope(&s.id).is_empty() => r#", "passed": true, "failed": [{"item": "the id in brackets", "why": "what is wrong and how you saw it"}], "untested": []"#,
            Kind::Check => r#", "passed": true, "untested": []"#,
            Kind::Crew => r#", "crew": {}"#,
            _ => "",
        };
        format!(
            "\nEnd your answer with this block and nothing after it:\n```json\n{{\"status\": \"done\", \"summary\": \"what whoever comes next must know\", \"proof\": [{}]{extra}}}\n```\n{}If you cannot go on without a decision or something you do not have, end with {{\"status\": \"blocked\", \"question\": \"...\"}} instead. Never say \"done\" for something you did not check.",
            match (s.done.is_empty(), s.kind) {
                (false, _) => "\"evidence for condition 1\", ...",
                (_, Kind::Check) => "\"what you opened or ran, and what you saw\", ...",
                _ => "",
            },
            match s.kind {
                Kind::Check if self.scope(&s.id).is_empty() => "`passed` is false if anything of the goal is not met; `summary` then says what.\n",
                Kind::Check => "`passed` is true only when every item and the goal itself are met, apart from what is in `untested`; then `failed` is []. What the goal needs and no item covers goes to the item closest to it.\n",
                _ => "",
            },
        )
    }
}

/// What to do for an item that starts now.
struct Job {
    run: String,
    item: String,
    agent: String,
    message: String,
    start: StartReq,
    /// Of a check: what it looks at.
    looks_at: Option<Vec<PathBuf>>,
}

impl Crews {
    pub fn open(cfg: Config, agents: Arc<Manager>, changed: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        let crews = load(&cfg.dir.join("crews.json"));
        let mut runs: Vec<Run> = load(&cfg.dir.join("crew-runs.json"));
        for r in &mut runs {
            let cut_off: Vec<String> = r.items.iter().filter(|i| i.state == ItemState::Working).map(|i| i.step.id.clone()).collect();
            for id in cut_off {
                r.missed(&id, "Muya was restarted in the middle of it.");
            }
        }
        let me = Arc::new(Self { cfg, agents, changed: Box::new(changed), inner: Mutex::new(Inner { crews, runs, looked: None, leaving: vec![] }), wake: Condvar::new(), awake: Mutex::new(None), found: Mutex::default(), awaited: Default::default(), answers: Default::default(), bell: Default::default() });
        let weak = Arc::downgrade(&me);
        let _ = std::thread::Builder::new().name("crews".into()).spawn(move || {
            while let Some(m) = weak.upgrade() {
                m.pause();
                m.tick();
            }
        });
        me
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Until the next look. Without an active run nothing happens until one starts; the long timeout only lets this end with its owner.
    fn pause(&self) {
        let g = self.lock();
        let t = if g.runs.iter().any(|r| r.state.is_active()) { self.cfg.every } else { self.cfg.remind.min(Duration::from_secs(60)) };
        let _ = self.wake.wait_timeout(g, t);
    }

    fn save_runs(&self, g: &Inner) -> Result<(), String> {
        // Every change of a state comes by here, so the right to the entries ends with the run.
        if let Some(handed) = self.agents.providers().map(|p| p.handed()) {
            for r in g.runs.iter().filter(|r| r.limited && matches!(r.state, RunState::Done | RunState::Stopped)) {
                handed.end(&super::handed::run_key(&r.id));
            }
        }
        let b = serde_json::to_vec(&g.runs).map_err(|e| e.to_string())?;
        atomic_write(&self.cfg.dir.join("crew-runs.json"), &b).inspect_err(|e| crate::debuglog::log(&format!("[crews] runs not saved: {e}")))
    }

    fn save_crews(&self, crews: &[Kept]) -> Result<(), String> {
        atomic_write(&self.cfg.dir.join("crews.json"), &serde_json::to_vec_pretty(crews).map_err(|e| e.to_string())?)
    }

    fn tick(&self) {
        self.skip_sleep();
        let mut moved = self.collect();
        // Each start takes a moment; what became free meanwhile is seen at the next look.
        while let Some(job) = self.next() {
            let (go_on, news) = self.begin(job);
            moved |= news;
            if !go_on {
                break;
            }
        }
        let (ended, left) = self.settle();
        if moved | ended | self.remind() {
            let _ = self.save_runs(&self.lock());
            (self.changed)();
            self.bell.ring();
        }
        for a in left {
            let _ = self.agents.stop(Who::Operator, &a, true);
        }
        let works = self.lock().runs.iter().any(|r| r.state == RunState::Running);
        self.stay_awake(works);
    }

    fn stay_awake(&self, on: bool) {
        let mut g = self.awake.lock().unwrap_or_else(|e| e.into_inner());
        if !on {
            if let Some(mut c) = g.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        } else if let (None, Some(bin)) = (g.as_ref(), &self.cfg.awake) {
            // It also ends with this process.
            *g = Command::new(bin).args(["-i", "-w", &std::process::id().to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok();
        }
    }

    /// The time an item may take does not run while the Mac sleeps, or while its agent waits for Muya or the operator.
    fn skip_sleep(&self) {
        let waiting = self.agents.waiting();
        let (now, up) = (now_ms(), Instant::now());
        let mut g = self.lock();
        let Some((t, u)) = g.looked.replace((now, up)) else { return };
        // `awake` leaves sleep out, so that it is not counted twice.
        let awake = up.duration_since(u);
        let slept = asleep(now.saturating_sub(t), awake);
        for i in g.runs.iter_mut().flat_map(|r| &mut r.items).filter(|i| i.state == ItemState::Working) {
            i.started_ms += slept + if waiting.contains(&i.agent) { awake.as_millis() as u64 } else { 0 };
        }
    }

    /// The session that started a run is to be told how it ended. Whoever changed the run saves it.
    fn tell(r: &mut Run) {
        if r.owner_tab.is_some() {
            let reason = if r.state == RunState::Done { Reason::Finished } else { Reason::Waiting };
            r.notice_due = Some(Due::new(reason, r.notice_due.as_ref()));
            (r.asked_ms, r.reminded) = (now_ms(), 0);
        }
    }

    /// A question that its owner heard and nobody answered since is due again. Runs of older versions have no time and stay quiet.
    fn remind(&self) -> bool {
        let (now, every) = (now_ms(), self.cfg.remind.as_millis() as u64);
        let mut any = false;
        for r in self.lock().runs.iter_mut().filter(|r| r.state == RunState::NeedsYou && r.owner_tab.is_some() && r.asked_ms > 0 && r.reminded < MAX_REMIND) {
            // While it could not be told, the time does not run.
            if r.notice_due.is_some() {
                r.asked_ms = now;
            } else if now.saturating_sub(r.asked_ms) >= every {
                r.notice_due = Some(Due::new(Reason::Waiting, None));
                (r.asked_ms, r.reminded, any) = (now, r.reminded + 1, true);
            }
        }
        any
    }

    /// As in [`Manager::on_notice`].
    pub fn on_notice(&self, ring: impl Fn() + Send + Sync + 'static) {
        self.bell.set(ring);
    }

    pub fn notices(&self) -> Vec<Notice> {
        let g = self.lock();
        g.runs.iter().filter_map(|r| Some((r, r.notice_due.clone()?, r.owner_tab.clone()?))).map(|(r, due, tab)| Notice {
            kind: Told::Crew,
            id: r.id.clone(),
            name: r.crew.name.clone(),
            owner: r.owner.clone(),
            owner_name: String::new(),
            tab,
            due,
            reading: self.awaited.has(&r.id) || self.answers.has(&r.id),
        }).collect()
    }

    pub fn change_notice(&self, id: &str, since_ms: u64, change: Change) -> bool {
        let mut g = self.lock();
        g.runs.iter_mut().find(|r| r.id == id).is_some_and(|r| change.on(&mut r.notice_due, since_ms)) && self.save_runs(&g).is_ok()
    }

    /// As in [`Manager::due_for`].
    fn due_for(&self, id: &str, tab: Option<&OwnerTab>) -> Option<u64> {
        let g = self.lock();
        let r = g.runs.iter().find(|r| r.id == id.trim())?;
        r.owner_tab.as_ref().zip(tab).filter(|(o, t)| o.is(t))?;
        r.notice_due.as_ref().map(|d| d.since_ms)
    }

    fn drop_due(&self, id: &str, since_ms: Option<u64>) {
        if let Some(since) = since_ms {
            self.change_notice(id.trim(), since, Change::Ended);
        }
    }

    pub fn answered(&self, id: &str, written: bool) {
        if let Some(since) = self.answers.end(id) {
            if written {
                self.change_notice(id, since, Change::Ended);
            }
            self.bell.ring();
        }
    }

    /// Whether a run ended, and the agents such runs had.
    fn settle(&self) -> (bool, Vec<String>) {
        let mut g = self.lock();
        let (mut ended, mut left) = (false, vec![]);
        for r in g.runs.iter_mut().filter(|r| r.state.is_active()) {
            r.settle();
            if !r.state.is_active() {
                ended = true;
                left.extend(r.items.iter().map(|i| i.agent.clone()).filter(|a| !a.is_empty()));
                Self::tell(r);
            }
        }
        (ended, left)
    }

    /// Looks at the agents that work and takes the answers of those that are finished.
    fn collect(&self) -> bool {
        let working: Vec<(String, String, String, u64, u64)> = self
            .lock()
            .runs
            .iter()
            .flat_map(|r| r.items.iter().filter(|i| i.state == ItemState::Working && !i.agent.is_empty()).map(|i| (r.id.clone(), i.step.id.clone(), i.agent.clone(), i.started_ms, r.crew.limits.minutes)))
            .collect();
        let mut moved = false;
        for (run, item, agent, started, minutes) in working {
            let v = self.agents.view(Who::Operator, &agent).unwrap_or_else(|e| json!({"state": "failed", "error": e}));
            let late = now_ms().saturating_sub(started) > minutes * self.cfg.minute.as_millis() as u64;
            let expired = self.agents.wait_expired(&agent);
            if expired.is_none() && (v["state"] == "restarting" || (matches!(v["state"].as_str(), Some("starting" | "working" | "waiting")) && !late)) {
                continue;
            }
            moved = true;
            let mut close = true;
            // Other work goes on elsewhere in the folder; only what the check looks at counts.
            let before = self.found().remove(&(run.clone(), item.clone()));
            let place = self.lock().runs.iter().find(|r| r.id == run).and_then(|r| r.items.iter().find(|i| i.step.id == item).map(|i| (r.cwd.clone(), r.claims(i))));
            let changed = before.zip(place).map(|(b, (cwd, own))| roles::touched(&b, &work_files(&cwd, &own))).unwrap_or_default();
            {
                let mut g = self.lock();
                let mut made = None;
                if let Some(r) = g.runs.iter_mut().find(|r| r.id == run) {
                    let scope = r.scope(&item);
                    let room = crew::MAX_ITEMS.saturating_sub(r.items.len());
                    let now: Tokens = serde_json::from_value(v["tokens"].clone()).unwrap_or_default();
                    let Some(i) = r.items.iter_mut().find(|i| i.step.id == item && i.state == ItemState::Working && i.agent == agent) else { continue };
                    let was = std::mem::replace(&mut i.seen, now);
                    let step = i.step.clone();
                    r.tokens = r.tokens + Tokens { read: now.read.saturating_sub(was.read), cached: now.cached.saturating_sub(was.cached), written: now.written.saturating_sub(was.written) };
                    let error = v["error"].as_str().unwrap_or_default();
                    if !is_plan_limit(error) {
                        r.waiting_ms = 0;
                    }
                    if let Some(why) = expired {
                        // Not its fault: the try and the turn are given back, and a person has to look.
                        let note = if why == super::waits::STAYED_LOCKED { format!("{why}. Unlock it and go on.") } else { why.into() };
                        r.take(&item, Answer::Blocked(note));
                        if let Some(i) = r.item(&item) {
                            i.tries = i.tries.saturating_sub(1);
                        }
                        r.turns = r.turns.saturating_sub(1);
                    } else if late {
                        r.missed(&item, &format!("It took longer than {minutes} minutes and was stopped."));
                    } else if is_plan_limit(error) {
                        self.wait(r, &item, self.cfg.again.as_millis() as u64);
                    } else if !error.is_empty() || v["state"] == "failed" {
                        r.missed(&item, &format!("The agent stopped with an error: {}", cut(error, 1000)));
                        // Its conversation may be what broke it.
                        if let Some(i) = r.item(&item) {
                            i.agent.clear();
                        }
                    } else if v["halted"] == true && v["lastReply"].as_str().unwrap_or_default().is_empty() {
                        r.take(&item, Answer::Blocked("Its agent was stopped by hand. How should it go on?".into()));
                    } else if v["state"] == "closed" && v["lastReply"].as_str().unwrap_or_default().is_empty() {
                        r.missed(&item, "It was closed in the middle of it.");
                    } else {
                        r.next_ms = 0;
                        match read_answer(&r.crew, &step, v["lastReply"].as_str().unwrap_or_default(), &scope, room) {
                            Ok(Answer::Done { failed, .. }) if step.kind == Kind::Check && failed.is_empty() && !r.is_as_it_was(&item, changed.clone()) => {
                                r.missed(&item, &format!("{} changed while the check before was at work. It is part of the work now: judge it too, and change nothing.", changed.join(", ")));
                                if let Some(i) = r.item(&item) {
                                    i.agent.clear();
                                }
                            }
                            Ok(a) => made = r.take(&item, a),
                            Err(e) => {
                                // The next message goes to the same agent, at once.
                                close = false;
                                r.missed(&item, &e);
                            }
                        }
                    }
                    if r.state == RunState::Waiting && r.next_ms == 0 {
                        r.state = RunState::Running;
                        r.note.clear();
                    }
                }
                if let Some(c) = made {
                    let may = g.runs.iter().find(|r| r.id == run).map(|r| slug(&r.replaces)).unwrap_or_default();
                    if let Err(e) = self.keep(&mut g, *c, "", |k| slug(&k.crew.name) == may) {
                        if let Some(r) = g.runs.iter_mut().find(|r| r.id == run) {
                            r.missed(&item, &e);
                        }
                    }
                }
                if close {
                    if let Some(r) = g.runs.iter().find(|r| r.id == run).filter(|r| r.items.iter().any(|i| i.step.id == item && r.changes_files(i))) {
                        let own = r.items.iter().filter(|i| i.step.id == item).flat_map(|i| r.claims(i)).collect();
                        g.leaving.push((agent.clone(), own));
                    }
                }
            }
            if close {
                let _ = self.agents.stop(Who::Operator, &agent, true);
            }
        }
        moved
    }

    /// Puts an item back without counting the try, and the run on hold.
    fn wait(&self, r: &mut Run, item: &str, ms: u64) {
        if let Some(i) = r.item(item) {
            i.state = ItemState::Open;
            i.tries = i.tries.saturating_sub(1);
        }
        r.turns = r.turns.saturating_sub(1);
        let now = now_ms();
        if r.waiting_ms == 0 {
            r.waiting_ms = now;
        }
        r.next_ms = now + ms;
        r.state = RunState::Waiting;
        r.note = "The plan is used up. It goes on by itself.".into();
        if now.saturating_sub(r.waiting_ms) > self.cfg.longest.as_millis() as u64 {
            r.state = RunState::NeedsYou;
            r.note = "The plan has been used up for too long. Go on when there is room again.".into();
            r.ended_ms = now;
            Self::tell(r);
        }
    }

    /// Claims the next item that can start: its turn has come, there is room, and no one works on its files.
    fn next(&self) -> Option<Job> {
        let leaving: Vec<String> = self.lock().leaving.iter().map(|l| l.0.clone()).collect();
        let gone: Vec<String> = leaving.into_iter().filter(|a| self.agents.view(Who::Operator, a).map_or(true, |v| matches!(v["state"].as_str(), Some("closed" | "failed")))).collect();
        let mut g = self.lock();
        g.leaving.retain(|l| !gone.contains(&l.0));
        let now = now_ms();
        let working = |kind: fn(&Run, &Item) -> bool| -> Vec<PathBuf> { g.runs.iter().flat_map(|r| r.items.iter().filter(move |i| i.state == ItemState::Working && kind(r, i)).flat_map(move |i| r.claims(i))).collect() };
        let mut changing = working(|r, i| r.changes_files(i));
        changing.extend(g.leaving.iter().flat_map(|l| l.1.clone()));
        // A check needs the work to hold still, and other checks do not disturb it.
        let looked_at = working(|_, i| i.step.kind == Kind::Check);
        for r in g.runs.iter_mut().filter(|r| r.state.is_active() && r.next_ms <= now) {
            if r.turns >= r.crew.limits.turns || r.items.iter().filter(|i| i.state == ItemState::Working).count() >= r.crew.limits.parallel {
                continue;
            }
            let after = r.after();
            let Some(at) = r.items.iter().position(|i| {
                r.is_ready(i, &after)
                    && !(r.changes_files(i) && (overlap(&changing, &r.claims(i)) || overlap(&looked_at, &r.claims(i))))
                    && !(i.step.kind == Kind::Check && overlap(&changing, &r.claims(i)))
            }) else { continue };
            r.turns += 1;
            let i = &mut r.items[at];
            (i.state, i.started_ms) = (ItemState::Working, now);
            i.tries += 1;
            let i = i.clone();
            let member = r.crew.member(&i.step.member).cloned().unwrap_or_default();
            let message = r.prompt(&i);
            let start = StartReq {
                // Never the name of an agent that is still closing.
                name: format!("{} · {} {}-{}", first(&r.crew.name, 24), first(&i.step.id, 24), &r.id[..4], r.turns),
                task: message.clone(),
                cwd: r.cwd.clone(),
                engine: member.engine.clone(),
                model: member.model.clone(),
                project_rules: r.project_rules,
                role: member.role.clone(),
                tools: Some(r.attached.get(&member.id).map(|a| a.tools.clone()).or_else(|| member.tools.clone()).unwrap_or_default()),
                seat: Some(seat(r, &member)),
                ..Default::default()
            };
            let looks_at = (i.step.kind == Kind::Check).then(|| r.claims(&i));
            return Some(Job { run: r.id.clone(), item: i.step.id, agent: i.agent, message, start, looks_at });
        }
        None
    }

    fn found(&self) -> MutexGuard<'_, HashMap<(String, String), BTreeMap<String, u64>>> {
        self.found.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts a claimed item. Whether more can start now, and whether there is something new to show.
    fn begin(&self, mut job: Job) -> (bool, bool) {
        if let Some(own) = &job.looks_at {
            let now = work_files(&job.start.cwd, own);
            self.found().insert((job.run.clone(), job.item.clone()), now);
        }
        // An agent whose own plan is used up cannot go on; a new one may get the other engine.
        if !job.agent.is_empty() && self.agents.view(Who::Operator, &job.agent).map_or(true, |v| !v["model"].as_str().unwrap_or_default().starts_with("muya-") && self.agents.engine(v["engine"].as_str().unwrap_or_default()) == Ready::Full) {
            job.agent.clear();
        }
        let full = job.agent.is_empty() && self.agents.is_full(&job.start.role, &job.start.engine, &job.start.model);
        let r = if full {
            Err("usage limit".to_string())
        } else if job.agent.is_empty() {
            self.agents.start(Who::Operator, job.start).map(|v| v["id"].as_str().unwrap_or_default().to_string())
        } else {
            self.agents.send(Who::Operator, &job.agent, &job.message).map(|()| job.agent.clone())
        };
        let mut lost = None;
        let mut g = self.lock();
        let run = g.runs.iter_mut().find(|r| r.id == job.run);
        let Some(run) = run.filter(|r| r.items.iter().any(|i| i.step.id == job.item && i.state == ItemState::Working)) else {
            // Stopped or removed while it started.
            drop(g);
            if let Ok(id) = r {
                let _ = self.agents.stop(Who::Operator, &id, true);
            }
            return (true, true);
        };
        let go_on = match r {
            Ok(id) => {
                let i = run.item(&job.item).expect("just found");
                if i.agent != id {
                    i.seen = Tokens::default();
                    lost = Some(std::mem::replace(&mut i.agent, id)).filter(|a| !a.is_empty());
                }
                run.state = RunState::Running;
                run.note.clear();
                (true, true)
            }
            // All places are taken by other agents: later, and not a try.
            Err(e) if e.contains(super::manager::NO_ROOM) => {
                run.turns = run.turns.saturating_sub(1);
                let i = run.item(&job.item).expect("just found");
                i.state = ItemState::Open;
                i.tries = i.tries.saturating_sub(1);
                let idle = !run.items.iter().any(|i| i.state == ItemState::Working);
                let news = idle && run.note != NO_PLACE;
                if news {
                    run.note = NO_PLACE.into();
                }
                (false, news)
            }
            Err(e) if is_plan_limit(&e) => {
                self.wait(run, &job.item, self.cfg.again.as_millis() as u64);
                (true, true)
            }
            Err(e) => {
                run.missed(&job.item, &format!("It could not be started: {e}"));
                if let Some(i) = run.item(&job.item) {
                    i.agent.clear();
                }
                (true, true)
            }
        };
        drop(g);
        if let Some(a) = lost {
            let _ = self.agents.stop(Who::Operator, &a, true);
        }
        go_on
    }

    // What callers do.

    fn find_crew(g: &Inner, name: &str) -> Result<Crew, String> {
        let s = slug(name);
        let all = || g.crews.iter().map(|k| k.crew.clone()).chain(crew::built_ins());
        all().find(|c| slug(&c.name) == s).ok_or_else(|| format!("There is no crew \"{name}\". The crews are: {}.", all().map(|c| c.name).collect::<Vec<_>>().join(", ")))
    }

    /// `may`: whether the crew that has this name already can be replaced.
    fn keep(&self, g: &mut Inner, c: Crew, by: &str, may: impl Fn(&Kept) -> bool) -> Result<(), String> {
        c.check()?;
        let s = slug(&c.name);
        if crew::built_ins().iter().any(|b| slug(&b.name) == s) {
            return Err(format!("\"{}\" is one of Muya's own crews. Give yours another name.", c.name));
        }
        let mut next = g.crews.clone();
        let c = Kept { by: by.into(), crew: c };
        match next.iter().position(|x| slug(&x.crew.name) == s) {
            Some(i) if !may(&next[i]) => return Err(format!("There is a crew \"{}\" already. Give this one another name. Only the operator and the session that wrote a crew can change it.", next[i].crew.name)),
            Some(i) => next[i] = c,
            None if next.len() >= MAX_CREWS => return Err("There are too many crews. Delete one first.".into()),
            None => next.push(c),
        }
        self.save_crews(&next)?;
        g.crews = next;
        Ok(())
    }

    /// As the operator.
    pub fn save(&self, c: Crew) -> Result<(), String> {
        self.save_as("", c)
    }

    fn save_as(&self, by: &str, c: Crew) -> Result<(), String> {
        self.keep(&mut self.lock(), c, by, |k| by.is_empty() || k.by == by)?;
        (self.changed)();
        Ok(())
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        {
            let mut g = self.lock();
            let mut next = g.crews.clone();
            next.retain(|k| slug(&k.crew.name) != slug(name));
            if next.len() == g.crews.len() {
                return Err("Only crews that were added can be deleted.".into());
            }
            self.save_crews(&next)?;
            g.crews = next;
        }
        (self.changed)();
        Ok(())
    }

    /// Added ones first.
    pub fn crews(&self) -> Vec<Value> {
        let g = self.lock();
        let all = |c: &Crew, by: Option<&str>| {
            let mut v = json!(c);
            v["builtIn"] = json!(by.is_none());
            v["by"] = json!(by.unwrap_or_default());
            v
        };
        g.crews.iter().map(|k| all(&k.crew, Some(&k.by))).chain(crew::built_ins().iter().map(|c| all(c, None))).collect()
    }

    pub fn run(&self, who: Who, q: RunReq) -> Result<Value, String> {
        let crew = Self::find_crew(&self.lock(), &q.name)?;
        self.begin_run(who, crew, q, "")
    }

    /// Has a crew written from a description, or `change`d. It is saved when it is finished.
    pub fn build(&self, wish: &str, change: &str) -> Result<Value, String> {
        if wish.trim().is_empty() {
            return Err("Describe what the crew should do.".into());
        }
        let mut by = crew::builder();
        by.steps[0].task += &if change.is_empty() {
            let taken: Vec<String> = self.crews().iter().filter_map(|c| c["name"].as_str().map(String::from)).collect();
            format!("\nThese names are taken: {}.", taken.join(", "))
        } else {
            let old = Self::find_crew(&self.lock(), change)?;
            let name = if crew::built_ins().iter().any(|b| b.name == old.name) { "Give it another name; this one stays as it is." } else { "Keep its name exactly." };
            format!("\nStart from this crew. The goal says what should be different. {name}\n{}", json!(old))
        };
        let dir = self.cfg.dir.join("crew-builder");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        self.begin_run(Who::Operator, by, RunReq { goal: wish.into(), tools: Some(vec![]), cwd: dir.to_string_lossy().into_owned(), ..Default::default() }, change)
    }

    fn begin_run(&self, who: Who, mut crew: Crew, q: RunReq, replaces: &str) -> Result<Value, String> {
        if q.goal.trim().is_empty() {
            return Err("Say what this run should reach (`goal`).".into());
        }
        if q.goal.len() > MAX_GOAL {
            return Err("The goal is too long (32 KB at most). Put the details in a file and name it.".into());
        }
        if !Path::new(q.cwd.trim()).is_absolute() {
            return Err("Give the folder as a full path.".into());
        }
        let cwd = std::fs::canonicalize(q.cwd.trim()).ok().filter(|p| p.is_dir()).ok_or("That folder does not exist.")?;
        if !q.only.is_empty() {
            if let Some(o) = q.only.iter().find(|o| !crew.steps.iter().any(|s| s.id == **o)) {
                return Err(format!("The crew has no step \"{o}\". Its steps are: {}.", crew.steps.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(", ")));
            }
            // The order stays: what came after a step that is left out comes after what that one waited for.
            let steps = crew.steps.clone();
            let after: HashMap<&str, Vec<&str>> = steps.iter().map(|s| (s.id.as_str(), s.after.iter().map(String::as_str).collect())).collect();
            crew.steps.retain(|s| q.only.contains(&s.id));
            for s in &mut crew.steps {
                let before = crew::before(&s.id, &after);
                s.after = steps.iter().map(|x| &x.id).filter(|x| before.contains(x.as_str()) && q.only.contains(x)).cloned().collect();
            }
        }
        if !q.secrets.is_empty() && matches!(who, Who::Operator) {
            return Err("FORBIDDEN: only a session in a Muya tab can hand on Password Store entries.".into());
        }
        let defaults = self.agents.providers().and_then(|p| p.default_tools());
        let attached = crew.members.iter().map(|m| {
            let files = m.files();
            let choice = q.tools.as_deref().or(m.tools.as_deref());
            let tools = super::tools::resolve(choice, defaults.as_deref(), !q.secrets.is_empty(), files).and_then(|a| {
                if !q.secrets.is_empty() && files != Files::Read {
                    super::tools::beside_list(&a.tools)?;
                }
                Ok(a)
            }).map_err(|e| format!("Member \"{}\": {e}", m.id))?;
            Ok::<_, String>((m.id.clone(), tools))
        }).collect::<Result<_, _>>()?;
        let handed = self.agents.providers().map(|p| p.handed());
        let entries = if q.secrets.is_empty() {
            vec![]
        } else {
            handed.ok_or("Password Store entries cannot be handed on here.")?.resolve(&q.secrets)?
        };
        let r = Run {
            id: new_id(),
            limited: !entries.is_empty(),
            attached,
            tool_defaults: Some(defaults.unwrap_or_default()),
            items: crew.steps.iter().map(|s| Item { step: s.clone(), ..Default::default() }).collect(),
            crew,
            goal: q.goal.trim().into(),
            cwd: cwd.to_string_lossy().into_owned(),
            project_rules: q.project_rules,
            owner: match who {
                Who::Operator => String::new(),
                Who::Agent(s) => s.into(),
            },
            created_ms: now_ms(),
            replaces: replaces.into(),
            owner_tab: q.owner_tab.clone().filter(|_| matches!(who, Who::Agent(_))),
            ..Default::default()
        };
        let mut v = view(&r);
        let id = r.id.clone();
        {
            let mut g = self.lock();
            if g.runs.iter().filter(|r| r.state.is_active()).count() >= 10 {
                return Err("10 runs are going on already. Wait for one to end, or stop one.".into());
            }
            // The oldest that are over make room; one that waits for an answer stays.
            while g.runs.len() >= MAX_RUNS {
                let i = g.runs.iter().position(|r| matches!(r.state, RunState::Done | RunState::Stopped)).ok_or("30 runs wait for an answer. Answer some, or stop them.")?;
                g.runs.remove(i);
            }
            g.runs.push(r);
            if let Err(e) = self.save_runs(&g) {
                g.runs.pop();
                return Err(e);
            }
            // Under the lock that a member needs to start.
            if let Some(handed) = handed.filter(|_| !entries.is_empty()) {
                v["secrets"] = json!(entries.iter().map(|e| e.label.clone()).collect::<Vec<_>>());
                if let Err(e) = handed.give(&super::handed::run_key(&id), entries) {
                    g.runs.pop();
                    let _ = self.save_runs(&g);
                    return Err(e);
                }
            }
        }
        self.wake.notify_all();
        (self.changed)();
        Ok(v)
    }

    fn mine<'a>(g: &'a mut Inner, who: Who, id: &str) -> Result<&'a mut Run, String> {
        let r = g.runs.iter_mut().find(|r| r.id == id.trim()).ok_or("There is no such run.")?;
        match who {
            Who::Agent(s) if s != r.owner => Err("FORBIDDEN: only the session that started this run, or the operator, can do that.".into()),
            _ => Ok(r),
        }
    }

    pub fn view(&self, who: Who, id: &str) -> Result<Value, String> {
        Self::mine(&mut self.lock(), who, id).map(|r| self.view_with(r))
    }

    fn view_with(&self, r: &Run) -> Value {
        let mut v = view(r);
        if r.limited {
            v["secrets"] = json!(self.agents.providers().and_then(|p| p.handed().labels(&super::handed::run_key(&r.id))).unwrap_or_default());
        }
        v
    }

    /// Newest first.
    pub fn runs(&self, who: Who) -> Vec<Value> {
        self.lock().runs.iter().rev().filter(|r| matches!(who, Who::Operator) || matches!(who, Who::Agent(s) if s == r.owner)).map(|r| self.view_with(r)).collect()
    }

    pub fn stop(&self, who: Who, id: &str) -> Result<(), String> {
        let agents: Vec<String> = {
            let mut g = self.lock();
            let r = Self::mine(&mut g, who, id)?;
            if r.state == RunState::Done || r.state == RunState::Stopped {
                return Err("This run is over.".into());
            }
            (r.state, r.ended_ms) = (RunState::Stopped, now_ms());
            r.note.clear();
            let mut stopped = vec![];
            for i in r.items.iter_mut().filter(|i| i.state == ItemState::Working) {
                i.state = ItemState::Open;
                i.tries = i.tries.saturating_sub(1);
                i.reason = "The run was stopped in the middle of it.".into();
                stopped.push(i.clone());
            }
            let r = &*r;
            let leaving: Vec<_> = stopped.iter().filter(|i| r.changes_files(i) && !i.agent.is_empty()).map(|i| (i.agent.clone(), r.claims(i))).collect();
            let all = r.items.iter().map(|i| i.agent.clone()).filter(|a| !a.is_empty()).collect();
            g.leaving.extend(leaving);
            let _ = self.save_runs(&g);
            all
        };
        for a in agents {
            let _ = self.agents.stop(Who::Operator, &a, true);
        }
        self.wake.notify_all();
        (self.changed)();
        Ok(())
    }

    /// Answers the question of an item, gives a failed one new tries, or without `item` goes on with a run that stopped.
    pub fn go_on(&self, who: Who, id: &str, item: &str, text: &str) -> Result<(), String> {
        {
            let mut g = self.lock();
            let r = Self::mine(&mut g, who, id)?;
            if r.state == RunState::Done {
                return Err("This run is done. Start a new one.".into());
            }
            let open: Vec<String> = r.items.iter().filter(|i| matches!(i.state, ItemState::Failed | ItemState::Blocked)).map(|i| i.step.id.clone()).collect();
            let chosen = if item.trim().is_empty() { open.clone() } else { vec![item.trim().to_string()] };
            if let Some(c) = chosen.iter().find(|c| !open.contains(c)) {
                return Err(format!("\"{c}\" is not waiting for an answer. {}", if open.is_empty() { "Nothing is.".into() } else { format!("These are: {}.", open.join(", ")) }));
            }
            if open.is_empty() && r.state.is_active() {
                return Err("This run goes on already.".into());
            }
            if text.trim().is_empty() && chosen.iter().any(|c| r.items.iter().any(|i| i.step.id == *c && i.state == ItemState::Blocked)) {
                return Err("It asked something. Write the answer.".into());
            }
            let stuck = r.turns >= r.crew.limits.turns || r.items.iter().any(|i| i.state == ItemState::Failed && chosen.contains(&i.step.id));
            match who {
                Who::Operator => r.again = 0,
                Who::Agent(_) if stuck && r.again >= MAX_AGAIN => return Err(format!("This run got new tries {MAX_AGAIN} times and is stuck again. Tell the user what is wrong; from here only the operator can go on with it, on the Agents page.")),
                Who::Agent(_) => r.again += u32::from(stuck),
            }
            for c in &chosen {
                let i = r.item(c).expect("in the list");
                let said = if text.trim().is_empty() { String::new() } else { format!("\nThe answer to that: {}", text.trim()) };
                i.reason = cut(&format!("{}{said}", i.reason), 8000);
                (i.state, i.tries) = (ItemState::Open, 0);
            }
            if chosen.is_empty() && !text.trim().is_empty() {
                let goal = format!("{}\n\nAdded later:\n{}", r.goal, text.trim());
                if goal.len() > MAX_GOAL {
                    return Err("The goal is too long with that (32 KB at most).".into());
                }
                r.goal = goal;
            }
            if r.turns >= r.crew.limits.turns {
                r.turns = 0;
            }
            r.state = RunState::Running;
            super::notice::drop_answered(&mut r.notice_due);
            r.note.clear();
            (r.ended_ms, r.waiting_ms, r.next_ms) = (0, 0, 0);
            self.save_runs(&g)?;
        }
        self.wake.notify_all();
        (self.changed)();
        Ok(())
    }

    pub fn remove(&self, id: &str) -> Result<(), String> {
        {
            let mut g = self.lock();
            if Self::mine(&mut g, Who::Operator, id)?.state.is_active() {
                return Err("Stop the run first.".into());
            }
            g.runs.retain(|r| r.id != id);
            self.save_runs(&g)?;
        }
        (self.changed)();
        Ok(())
    }

    /// One broker request of `OPS`. `caller` is the verified session, `pid` the peer process.
    pub fn agent_op(&self, line: &str, caller: &str, pid: Option<i32>) -> Value {
        self.agent_op_in(line, caller, pid, None)
    }

    /// [`agent_op`](Self::agent_op) of a caller in the Muya tab `tab`.
    pub fn agent_op_in(&self, line: &str, caller: &str, pid: Option<i32>, tab: Option<OwnerTab>) -> Value {
        let r = (|| -> Result<Value, String> {
            let v: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
            if pid.is_some_and(|p| self.agents.guest(p).is_some()) {
                return Err("FORBIDDEN: a background agent cannot use crews.".into());
            }
            if caller.is_empty() {
                return Err("UNVERIFIED_CALLER: only an agent in a Muya tab can use crews.".into());
            }
            let (who, text) = (Who::Agent(caller), |k: &str| v[k].as_str().unwrap_or_default().to_string());
            match v["op"].as_str().unwrap_or_default() {
                "list_crews" if v["guide"] == true => Ok(json!({"guide": crew::GUIDE})),
                "list_crews" if !text("name").is_empty() => Ok(json!({"crew": Self::find_crew(&self.lock(), &text("name"))?})),
                "list_crews" => {
                    let mut all = self.crews();
                    for c in &mut all {
                        // The whole definition comes with `name`.
                        let steps: Vec<Value> = c["steps"].as_array().into_iter().flatten().map(|s| json!({"id": s["id"], "title": s["title"], "member": s["member"], "after": s["after"]})).collect();
                        *c = json!({"name": c["name"], "description": c["description"], "builtIn": c["builtIn"], "steps": steps});
                    }
                    Ok(json!({"crews": all}))
                }
                "save_crew" => {
                    let c: Crew = serde_json::from_value(v["crew"].clone()).map_err(|e| format!("`crew`: {e}. list_crews(guide: true) explains the format."))?;
                    let name = c.name.clone();
                    self.save_as(caller, c)?;
                    Ok(json!({"saved": name}))
                }
                "run_crew" => {
                    let q = RunReq { owner_tab: tab.clone(), ..serde_json::from_value(v.clone()).map_err(|e| e.to_string())? };
                    let run = self.run(who, q)?;
                    Ok(json!({"attached": run["attached"], "run": run}))
                }
                "read_crew_run" => {
                    let id = text("run").trim().to_string();
                    let step = v.get("step").map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty())
                        .ok_or("`step` must be a step id.")).transpose()?;
                    let offset = v.get("offset").map(|v| v.as_u64().and_then(|n| usize::try_from(n).ok())
                        .ok_or("`offset` must be a non-negative byte offset.")).transpose()?;
                    if offset.is_some() && step.is_none() {
                        return Err("Give `step` with `offset`.".into());
                    }
                    if id.is_empty() {
                        if step.is_some() { return Err("Give `run` with `step`.".into()); }
                        return Ok(json!({"runs": self.runs(who)}));
                    }
                    let wait = v["waitSeconds"].as_u64().unwrap_or(0).min(MAX_WAIT);
                    let end = Instant::now() + Duration::from_secs(wait);
                    let mine = |r: &Run| r.id == id && r.owner_tab.as_ref().zip(tab.as_ref()).is_some_and(|(o, t)| o.is(t));
                    let _waiter = (wait > 0 && self.lock().runs.iter().any(mine)).then(|| self.awaited.wait(&id));
                    loop {
                        let result = {
                            let mut g = self.lock();
                            let r = Self::mine(&mut g, who, &id)?;
                            (r.state != RunState::Running || Instant::now() >= end)
                                .then(|| read_result(self.view_with(r), r, step, offset.unwrap_or(0))).transpose()?
                        };
                        if let Some(r) = result {
                            if let Some(since) = self.due_for(&id, tab.as_ref()).filter(|_| !matches!(r["state"].as_str(), Some("running" | "waiting"))) {
                                self.answers.begin(&id, since);
                            }
                            return Ok(json!({"run": r}));
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
                "continue_crew_run" => {
                    let before = self.due_for(&text("run"), tab.as_ref());
                    self.go_on(who, &text("run"), &text("item"), &text("text"))?;
                    self.drop_due(&text("run"), before);
                    Ok(json!({"run": self.view(who, &text("run"))?}))
                }
                "stop_crew_run" => {
                    let before = self.due_for(&text("run"), tab.as_ref());
                    self.stop(who, &text("run"))?;
                    self.drop_due(&text("run"), before);
                    Ok(json!({"run": self.view(who, &text("run"))?}))
                }
                o => Err(format!("unknown op '{o}'")),
            }
        })();
        match r {
            Ok(mut v) => {
                v["ok"] = json!(true);
                // Whoever wants the tasks again reads the crew.
                for i in v.pointer_mut("/run/items").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
                    for k in ["task", "done", "after", "files", "startedMs"] {
                        i.remove(k);
                    }
                }
                v
            }
            Err(e) => json!({"ok": false, "error": e}),
        }
    }
}

fn work_files(cwd: &str, own: &[PathBuf]) -> BTreeMap<String, u64> {
    let top = PathBuf::from(cwd.to_lowercase());
    roles::files(cwd, std::env::var_os("HOME").as_deref().map(Path::new), |n| own.iter().any(|o| top.join(n.to_lowercase()).starts_with(o)))
}

fn seat(r: &Run, m: &Member) -> Seat {
    Seat { run: r.id.clone(), crew: r.crew.name.clone(), text: m.does.clone(), files: m.files, owner: Some(r.owner.clone()), limited: r.limited,
        no_tools: r.attached.get(&m.id).map_or_else(|| m.tools.as_ref().is_some_and(Vec::is_empty), |a| a.no_tools),
        tool_defaults: r.tool_defaults.clone() }
}

/// Without the definition: whoever wants it asks for the crew.
fn view(r: &Run) -> Value {
    let mut v = json!(r);
    let o = v.as_object_mut().expect("a run is an object");
    o.insert("crew".into(), json!(r.crew.name));
    o.insert("limits".into(), json!(r.crew.limits));
    for k in ["ownerTab", "noticeDue", "askedMs", "reminded"] {
        o.remove(k);
    }
    for i in o["items"].as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut) {
        i.remove("seen");
        i.remove("finishedOrder");
        i.remove("touched");
    }
    v
}

/// The MCP read: one paged report and just a first line for each other step.
fn read_result(mut v: Value, run: &Run, step: Option<&str>, offset: usize) -> Result<Value, String> {
    let full = match step {
        Some(id) => Some(run.items.iter().find(|i| i.step.id == id).ok_or("There is no such step in this run.")?),
        None => run.items.iter().filter(|i| matches!(i.state, ItemState::Done | ItemState::Failed | ItemState::Blocked)
            || (i.finished_order > 0 && !i.summary.is_empty()))
            .max_by_key(|i| (i.finished_order, i.started_ms)),
    };
    let items = v["items"].as_array_mut().expect("a run has items");
    if let Some(id) = step {
        items.retain(|i| i["id"] == id);
    }
    for i in items {
        for key in ["reason", "summary", "proof"] {
            i.as_object_mut().expect("an item is an object").remove(key);
        }
        if let Some(item) = full.filter(|item| i["id"] == item.step.id.as_str()) {
            let mut report = String::new();
            for (label, text) in [(if item.state == ItemState::Blocked { "asks" } else { "why" }, &item.reason), ("result", &item.summary)] {
                if !text.is_empty() { report += &format!("  {label}: {text}\n"); }
            }
            for proof in &item.proof { report += &format!("  evidence: {proof}\n"); }
            if offset > report.len() || !report.is_char_boundary(offset) {
                return Err("Use the offset given in the previous report page.".into());
            }
            let mut end = report.len().min(offset + REPORT_PAGE);
            while !report.is_char_boundary(end) { end -= 1; }
            i["report"] = json!(&report[offset..end]);
            if end < report.len() { i["nextOffset"] = json!(end); }
        } else if let Some(item) = run.items.iter().find(|item| i["id"] == item.step.id.as_str()) {
            let text = if item.reason.is_empty() { &item.summary } else { &item.reason };
            i["preview"] = json!(cut(text.split(['\n', '\r']).next().unwrap_or_default(), PREVIEW_BYTES));
        }
    }
    if !run.items.is_empty() {
        v["readSteps"] = json!(true);
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reach3_check_asks_for_sources() {
        let r = Run::default();
        let item = Item { step: Step { kind: Kind::Check, id: "check".into(), ..Default::default() }, ..Default::default() };
        assert!(r.prompt(&item).contains("say which tool or file it came from and treat it as not shown if it has no source"));
    }

    #[test]
    fn read_reports_the_last_completed_step_and_pages_a_selected_step() {
        let mut run = Run { items: ["review", "work"].into_iter().map(|id| Item {
            step: Step { id: id.into(), ..Default::default() }, ..Default::default()
        }).collect(), ..Default::default() };
        let report = "éx".repeat(REPORT_PAGE);
        let answer = |summary: &str| Answer::Done {
            summary: summary.into(), proof: vec!["Evidence".into()], todo: vec![], failed: vec![], crew: None,
        };
        let _ = run.take("work", answer("First line\nPrivate to the full report"));
        let _ = run.take("review", answer(&report));
        let read = |step, offset| read_result(view(&run), &run, step, offset).unwrap();
        let all = read(None, 0);
        assert_eq!(all["items"][1]["preview"], "First line");
        assert!(all["items"][1].get("report").is_none());
        assert!(!all.to_string().contains("Private to the full report"));
        assert_eq!(all["readSteps"], true);
        let first = &all["items"][0];
        let mut pages = first["report"].as_str().unwrap().to_string();
        let mut next = first["nextOffset"].as_u64();
        while let Some(offset) = next {
            assert_eq!(offset as usize, pages.len(), "each page goes on where the last one stopped");
            let page = read(Some("review"), offset as usize);
            pages += page["items"][0]["report"].as_str().unwrap();
            next = page["items"][0]["nextOffset"].as_u64();
        }
        assert_eq!(pages, format!("  result: {report}\n  evidence: Evidence\n"));
        let work = read(Some("work"), 0);
        assert_eq!(work["items"].as_array().unwrap().len(), 1);
        assert!(work["items"][0]["report"].as_str().unwrap().contains("Private to the full report"));
    }

    #[test]
    fn only_real_sleep_is_taken_off_the_time_of_an_item() {
        assert_eq!(asleep(3_600_500, Duration::from_millis(500)), 3_600_000);
        assert_eq!((asleep(60_100, Duration::from_secs(60)), asleep(0, Duration::from_secs(1))), (0, 0));
    }
}
