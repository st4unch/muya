//! What a crew is (docs/prd-agent-crews.md): members and steps as data, the rules a definition must follow, and what counts as an
//! answer to an item. Nothing here starts anything; `crew_run` does.

use super::roles::{self, Files};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

/// Items on one todo, those a plan adds included.
pub const MAX_ITEMS: usize = 60;
const MAX_TEXT: usize = 8000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Crew {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub members: Vec<Member>,
    pub steps: Vec<Step>,
    #[serde(default)]
    pub limits: Limits,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Member {
    pub id: String,
    /// Its instructions, beside those of the role.
    #[serde(default)]
    pub does: String,
    /// A ready-made agent; it also decides about files.
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub files: Files,
    #[serde(default)]
    pub engine: String,
    #[serde(default)]
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    #[default]
    Work,
    /// Its answer adds items to the todo.
    Plan,
    /// Judges the work before it.
    Check,
    /// Its answer is a crew. Only Muya's own builder has this kind.
    Crew,
}

/// A step of a crew, and one item of a plan's answer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Step {
    pub id: String,
    pub title: String,
    pub member: String,
    pub task: String,
    /// Conditions. Each needs evidence in the answer.
    #[serde(default)]
    pub done: Vec<String>,
    #[serde(default)]
    pub after: Vec<String>,
    /// What it changes, relative to the folder. Empty = could be anything.
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Limits {
    pub tries: u32,
    pub parallel: usize,
    pub turns: u32,
    pub minutes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { tries: 3, parallel: 3, turns: 60, minutes: 60 }
    }
}

/// For whoever writes a crew: `list_crews` with `guide`, and Muya's builder.
pub const GUIDE: &str = r#"A crew is JSON:
{"name": "Bug fixers", "description": "one line",
 "members": [{"id": "coder", "does": "its instructions", "role": "worker"}],
 "steps": [{"id": "fix", "title": "Fix it", "kind": "work", "member": "coder", "task": "what to do", "done": ["a condition someone can check"], "after": [], "files": []}],
 "limits": {"tries": 3, "parallel": 3, "turns": 60, "minutes": 60}}
Members: `role` is planner (reads only), worker (changes files), verifier (runs checks) or recheck (reads only, looks for mistakes). Without a role set `files` to change, check or read, and write the whole job into `does`. Omit `tools` to use the operator’s defaults or use [] for none. An explicit list attaches only the named groups or tools: ssh, secrets, mcp, skills, sessions, operations, schedules, bridge, misc. Defaults are not attached to a run with a `secrets` list. `engine` (claude, pi) and `model` only if the user wants certain ones; take a model name from background_agent_models, never from memory.
Steps start when everything in `after` is done; steps that do not depend on each other run at the same time. A member gets the results of the steps in its `after`, and the goal of the run.
- kind work: needs at least one condition in `done`. Write conditions that a look at the result can settle later ("the tests pass"), not wishes ("good quality") and not how things were before ("b.txt is unchanged"). `files` names the paths it changes, relative to the folder; without them it runs alone.
- kind plan: the member's answer adds items to the todo, each for one of the crew's members. Use it when the work is only known at run time. A step after a plan waits for all of its items.
- kind check: a member that did none of the work and does not change files (role verifier or recheck) judges all work before it. What it fails goes back to whoever did it, and is checked again. End a crew with a check.
Use as few members as the work needs, each with a job no other has. Ids are lowercase letters, digits and dashes. Keep instructions and tasks general: the goal comes with each run."#;

pub fn slug(name: &str) -> String {
    let s: String = name.trim().to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-")
}

fn is_id(s: &str) -> bool {
    (1..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn text(what: &str, s: &str, max: usize) -> Result<(), String> {
    if s.trim().is_empty() {
        return Err(format!("{what} is empty."));
    }
    if s.len() > max {
        return Err(format!("{what} is too long ({max} characters at most)."));
    }
    Ok(())
}

impl Member {
    pub fn files(&self) -> Files {
        roles::find(&self.role).map_or(self.files, |r| r.files)
    }

    fn check(&self) -> Result<(), String> {
        if !is_id(&self.id) {
            return Err(format!("Member \"{}\": an id has 1 to 32 lowercase letters, digits or dashes.", self.id));
        }
        let who = format!("Member \"{}\"", self.id);
        if self.role.is_empty() {
            text(&format!("{who}: `does`"), &self.does, MAX_TEXT)?;
        } else {
            roles::find(&self.role).map_err(|e| format!("{who}: {e}"))?;
            if self.does.len() > MAX_TEXT {
                return Err(format!("{who}: `does` is too long."));
            }
        }
        if !["", "claude", "pi"].contains(&self.engine.as_str()) {
            return Err(format!("{who}: the engine is claude or pi."));
        }
        if !super::manager::is_model(&self.model) {
            return Err(format!("{who}: that is not a model name."));
        }
        super::tools::check(self.tools.as_deref().unwrap_or_default(), self.files()).map(|_| ()).map_err(|e| format!("{who}: {e}"))
    }
}

impl Step {
    /// What does not depend on the other steps.
    fn check_alone(&self, members: &[Member]) -> Result<(), String> {
        let what = format!("Step \"{}\"", self.id);
        text(&format!("{what}: `title`"), &self.title, 200)?;
        text(&format!("{what}: `task`"), &self.task, MAX_TEXT)?;
        if !members.iter().any(|m| m.id == self.member) {
            return Err(format!("{what}: there is no member \"{}\". The members are: {}.", self.member, members.iter().map(|m| m.id.as_str()).collect::<Vec<_>>().join(", ")));
        }
        if self.kind == Kind::Work && self.done.is_empty() {
            return Err(format!("{what}: `done` needs at least one condition that shows it is finished."));
        }
        if self.done.len() > 20 {
            return Err(format!("{what}: 20 conditions at most."));
        }
        for d in &self.done {
            text(&format!("{what}: a condition in `done`"), d, 1000)?;
        }
        for f in &self.files {
            claim(Path::new("/"), f).map_err(|e| format!("{what}: {e}"))?;
        }
        Ok(())
    }
}

/// A path an item changes. Everything from the first wildcard on belongs to it.
fn claim(cwd: &Path, file: &str) -> Result<PathBuf, String> {
    let mut out = cwd.to_path_buf();
    for c in Path::new(file.trim()).components() {
        match c {
            Component::CurDir => {}
            Component::Normal(n) if n.to_string_lossy().contains(['*', '?', '[', '{']) => break,
            Component::Normal(n) => out.push(n),
            _ => return Err(format!("\"{file}\" must be a path inside the folder.")),
        }
    }
    // The disk of a Mac does not tell upper from lower case.
    Ok(PathBuf::from(out.to_string_lossy().to_lowercase()))
}

/// What an item with these `files` may change in `cwd`.
pub fn claims(cwd: &str, files: &[String]) -> Vec<PathBuf> {
    let whole = || PathBuf::from(cwd.to_lowercase());
    if files.is_empty() {
        return vec![whole()];
    }
    files.iter().map(|f| claim(Path::new(cwd), f).unwrap_or_else(|_| whole())).collect()
}

pub fn overlap(a: &[PathBuf], b: &[PathBuf]) -> bool {
    a.iter().any(|x| b.iter().any(|y| x.starts_with(y) || y.starts_with(x)))
}

/// Ids each once, known and without a circle.
fn check_order(steps: &[Step]) -> Result<(), String> {
    let mut seen = HashSet::new();
    for s in steps {
        if !is_id(&s.id) {
            return Err(format!("Step \"{}\": an id has 1 to 32 lowercase letters, digits or dashes.", s.id));
        }
        if !seen.insert(s.id.as_str()) {
            return Err(format!("Two steps have the id \"{}\".", s.id));
        }
    }
    for s in steps {
        if let Some(a) = s.after.iter().find(|a| !seen.contains(a.as_str())) {
            return Err(format!("Step \"{}\" comes after \"{a}\", which does not exist.", s.id));
        }
    }
    let mut done: HashSet<&str> = HashSet::new();
    while done.len() < steps.len() {
        let next: Vec<&str> = steps.iter().filter(|s| !done.contains(s.id.as_str()) && s.after.iter().all(|a| done.contains(a.as_str()))).map(|s| s.id.as_str()).collect();
        if next.is_empty() {
            let left: Vec<&str> = steps.iter().map(|s| s.id.as_str()).filter(|i| !done.contains(i)).collect();
            return Err(format!("These steps wait for each other in a circle: {}.", left.join(", ")));
        }
        done.extend(next);
    }
    Ok(())
}

impl Crew {
    pub fn member(&self, id: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.id == id)
    }

    /// Members that judge, and so may do none of the work.
    fn judges(&self) -> HashSet<&str> {
        self.steps.iter().filter(|s| s.kind == Kind::Check).map(|s| s.member.as_str()).collect()
    }

    pub fn check(&self) -> Result<(), String> {
        if slug(&self.name).is_empty() || self.name.trim().chars().count() > 64 || self.name.chars().any(char::is_control) {
            return Err("Give the crew a name of 1 to 64 characters.".into());
        }
        if self.description.len() > 500 {
            return Err("The description is too long (500 characters at most).".into());
        }
        if !(1..=12).contains(&self.members.len()) || !(1..=30).contains(&self.steps.len()) {
            return Err("A crew has 1 to 12 members and 1 to 30 steps.".into());
        }
        let l = &self.limits;
        if !(1..=5).contains(&l.tries) || !(1..=5).contains(&l.parallel) || !(1..=200).contains(&l.turns) || !(1..=240).contains(&l.minutes) {
            return Err("Limits: tries 1 to 5, parallel 1 to 5, turns 1 to 200, minutes 1 to 240.".into());
        }
        let mut ids = HashSet::new();
        for m in &self.members {
            m.check()?;
            if !ids.insert(m.id.as_str()) {
                return Err(format!("Two members have the id \"{}\".", m.id));
            }
        }
        check_order(&self.steps)?;
        let judges = self.judges();
        for s in &self.steps {
            s.check_alone(&self.members)?;
            match s.kind {
                Kind::Crew => return Err(format!("Step \"{}\": the kind is work, plan or check.", s.id)),
                Kind::Check if self.member(&s.member).is_some_and(|m| m.files() == Files::Change) => {
                    return Err(format!("Step \"{}\" is a check, but \"{}\" may change files. Give it the role verifier or recheck, or `files`: \"check\".", s.id, s.member));
                }
                Kind::Work | Kind::Plan if judges.contains(s.member.as_str()) => {
                    return Err(format!("\"{}\" would check work it did itself (step \"{}\"). Use another member for the check.", s.member, s.id));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The items a plan (step `plan`) adds, with ids of their own.
    fn planned(&self, plan: &str, todo: Vec<Step>, room: usize) -> Result<Vec<Step>, String> {
        if todo.is_empty() {
            return Err("`todo` is empty. If nothing is to be done, answer \"blocked\" and say why.".into());
        }
        if todo.len() > room {
            return Err(format!("The todo has room for {room} more items."));
        }
        check_order(&todo)?;
        let judges = self.judges();
        let own = |id: &str| format!("{plan}.{id}");
        todo.into_iter()
            .map(|mut s| {
                s.check_alone(&self.members)?;
                if s.kind != Kind::Work {
                    return Err(format!("Step \"{}\": a planned item is always work.", s.id));
                }
                if judges.contains(s.member.as_str()) {
                    return Err(format!("Step \"{}\": \"{}\" checks the work later, so it cannot do it.", s.id, s.member));
                }
                s.id = own(&s.id);
                s.after = s.after.iter().map(|a| own(a)).collect();
                Ok(s)
            })
            .collect()
    }
}

/// An answer that counts.
#[derive(Debug, PartialEq)]
pub enum Answer {
    Done { summary: String, proof: Vec<String>, todo: Vec<Step>, failed: Vec<(String, String)>, crew: Option<Box<Crew>> },
    Blocked(String),
    /// A check with no item it could send back.
    NotPassed(String),
}

#[derive(Deserialize)]
struct Raw {
    status: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    question: String,
    #[serde(default)]
    proof: Vec<String>,
    todo: Option<Vec<Step>>,
    failed: Option<Vec<Fail>>,
    passed: Option<bool>,
    /// What a check could not test where it runs. Not a fault of the work, so it fails no item.
    #[serde(default)]
    untested: Vec<String>,
    crew: Option<Value>,
}

#[derive(Deserialize)]
struct Fail {
    item: String,
    why: String,
}

/// The last block of a reply: agents may write anything before it.
fn block(reply: &str) -> &str {
    // Only at the start of a line: inside the block a text may name such a fence.
    let from = if reply.starts_with("```json") { Some(7) } else { None }.max(reply.rfind("\n```json").map(|i| i + 8));
    let rest = from.map_or(reply, |i| &reply[i..]);
    rest.rfind("```").filter(|_| from.is_some()).map_or(rest, |i| &rest[..i]).trim()
}

/// `scope`: the items a check may fail. `room`: how many items a plan may add.
pub fn read_answer(crew: &Crew, step: &Step, reply: &str, scope: &[String], room: usize) -> Result<Answer, String> {
    let raw: Raw = serde_json::from_str(block(reply)).map_err(|e| format!("Your answer did not end with the JSON block that was asked for ({e})."))?;
    match raw.status.as_str() {
        "blocked" if raw.question.trim().is_empty() => return Err("\"blocked\" needs a `question`.".into()),
        "blocked" => return Ok(Answer::Blocked(raw.question.trim().into())),
        "done" => {}
        o => return Err(format!("`status` is \"done\" or \"blocked\", not \"{o}\".")),
    }
    if raw.summary.trim().is_empty() {
        return Err("`summary` is empty.".into());
    }
    let todo = if step.kind == Kind::Plan { crew.planned(&step.id, raw.todo.ok_or("`todo` is missing.")?, room)? } else { vec![] };
    let mut failed = vec![];
    if step.kind == Kind::Check && !scope.is_empty() {
        for f in raw.failed.ok_or("`failed` is missing. It is [] if everything passed.")? {
            if !scope.contains(&f.item) {
                return Err(format!("`failed` names \"{}\", which is not one of the items to check: {}.", f.item, scope.join(", ")));
            }
            if f.why.trim().is_empty() {
                return Err(format!("`failed`: say why \"{}\" failed.", f.item));
            }
            failed.push((f.item, f.why.trim().into()));
        }
    }
    if step.kind == Kind::Check && failed.is_empty() {
        match raw.passed {
            Some(true) => {}
            Some(false) if scope.is_empty() => return Ok(Answer::NotPassed(raw.summary.trim().into())),
            Some(false) => return Err("`passed` is false, but `failed` names no item. Name the one closest to what is wrong.".into()),
            None => return Err("`passed` is missing: true or false.".into()),
        }
    }
    let proof: Vec<String> = raw.proof.into_iter().filter(|p| !p.trim().is_empty()).collect();
    // A check that found something has said what matters.
    if failed.is_empty() && proof.len() < step.done.len() {
        return Err(format!("`proof` must hold one piece of evidence for each of the {} conditions, in their order.", step.done.len()));
    }
    if step.kind == Kind::Check && failed.is_empty() && proof.is_empty() {
        return Err("`proof` is empty. Passing needs evidence: what you opened or ran, and what you saw.".into());
    }
    let made = if step.kind == Kind::Crew {
        let c: Crew = serde_json::from_value(raw.crew.ok_or("`crew` is missing.")?).map_err(|e| format!("`crew`: {e}"))?;
        c.check()?;
        Some(Box::new(c))
    } else {
        None
    };
    let mut summary = raw.summary.trim().to_string();
    let untested: Vec<&str> = raw.untested.iter().map(|u| u.trim()).filter(|u| !u.is_empty()).collect();
    if step.kind == Kind::Check && !untested.is_empty() {
        summary += &format!("\nNot tested: {}", untested.join("; "));
    }
    Ok(Answer::Done { summary, proof, todo, failed, crew: made })
}

/// Everything `id` waits for, directly or not. `after` maps an item to what it waits for.
pub fn before<'a>(id: &str, after: &HashMap<&'a str, Vec<&'a str>>) -> HashSet<&'a str> {
    let mut out = HashSet::new();
    let mut open: Vec<&str> = after.get(id).cloned().unwrap_or_default();
    while let Some(i) = open.pop() {
        if let Some((key, next)) = after.get_key_value(i) {
            if out.insert(*key) {
                open.extend(next);
            }
        }
    }
    out
}

fn built_in(json: &str) -> Crew {
    serde_json::from_str(json).expect("a built-in crew is valid")
}

/// The crews every Muya has.
pub fn built_ins() -> Vec<Crew> {
    [include_str!("crews/developer.json"), include_str!("crews/daily.json"), include_str!("crews/video.json")].map(built_in).into()
}

/// Muya's own crew of one that writes crews.
pub fn builder() -> Crew {
    Crew {
        name: "Crew builder".into(),
        members: vec![Member { id: "builder".into(), files: Files::Read, does: format!("You design crews of agents. Write the smallest crew that does the described kind of work from start to end without a person.\n\n{GUIDE}"), model: "opus".into(), engine: "claude".into(), ..Default::default() }],
        steps: vec![Step { id: "write".into(), title: "Write the crew".into(), member: "builder".into(), kind: Kind::Crew, task: "Write the crew that the goal describes. Use the language of the goal for names, titles and instructions.".into(), ..Default::default() }],
        ..Default::default()
    }
}
