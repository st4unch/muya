//! Ready-made agents (docs/prd-default-agents.md): Planner, Worker, Verifier, Recheck. A role names no engine and no model: it says
//! what to do, how strong the model must be and what may happen to files. The operator can change parts of it; both that and the
//! counts live in one file of Muya's state folder.

use super::providers::DefaultModel;
use super::Tokens;
use crate::fsutil::atomic_write;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

/// What an agent may do with the files of its folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Files {
    #[default]
    Change,
    /// No editing tools. The shell may write, because builds and tests must.
    Check,
    /// No editing tools, and a sandbox closes the folder for writing.
    Read,
}

pub struct Role {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub text: &'static str,
    /// Needs the strongest model.
    pub strong: bool,
    pub files: Files,
    /// The automatic choice, in this order.
    pub engines: [&'static str; 2],
}

pub const ROLES: [Role; 4] = [
    Role {
        id: "planner",
        name: "Planner",
        description: "Reads the project and turns a goal into small steps. Changes nothing.",
        text: "Your role is Planner. Do not change any file; you write the plan, someone else carries it out without seeing what you read. \
Look at the code before you decide, and follow the patterns it already has. Prefer the smallest change that reaches the goal. \
Answer with: Goal (one sentence). Steps (numbered, small, each with the files it touches and the command or observation that proves it worked). \
Risks (what could break, and what you could not find out). Say so when the goal is unclear or already met.",
        strong: true,
        files: Files::Read,
        engines: ["claude", "pi"],
    },
    Role {
        id: "worker",
        name: "Worker",
        description: "Does one described task and runs the checks closest to it.",
        text: "Your role is Worker. Do exactly the task you were given, no more: no extra features and no clean-up beside it. \
Follow the style of the code around your change. When you change what a function, a type or a command does, look up who uses it and which tests name it, and update them. \
When you call something that exists, read what else it does. Run the checks closest to what you changed and fix what you broke. \
Do not commit or push unless the task says so. \
Answer with: Changed (files, and what in each). Checked (commands and their results). Left (what is open, what you decided yourself, every change in behaviour that the task did not name, and the checks you could not run, with their commands). Never call something done that you did not check.",
        strong: false,
        files: Files::Change,
        engines: ["claude", "pi"],
    },
    Role {
        id: "verifier",
        name: "Verifier",
        description: "Runs the checks and compares the result with the task, point by point.",
        text: "Your role is Verifier. Decide whether the work does what the task asked. Do not repair anything: no source file may change. \
Do not trust reports, including the one you may have been given; run the thing yourself. Split the task into points and test each one, \
with ordinary input and with the input most likely to break it. \
Answer with one line per point: PASS, FAIL or NOT CHECKED, the command, and the part of its output that shows it. \
A point you could not test is NOT CHECKED, never PASS. End with one line: overall PASS only if every point passed.",
        strong: false,
        files: Files::Check,
        engines: ["claude", "pi"],
    },
    Role {
        id: "recheck",
        name: "Recheck",
        description: "Looks with fresh eyes for what the others missed. Changes nothing.",
        text: "Your role is Recheck, a second and independent look. Do not change any file. Start from the change itself (`git diff`, `git log`, or the files you were given), \
not from what others concluded about it. Look for what goes wrong in use: wrong results, lost data, broken callers, missing cases, security holes. \
Follow each suspicion through the code until you can name the input that fails, and drop those you cannot. Style is not a finding. \
Answer with the findings, worst first: file and line, what happens, with which input. If there are none, say so and list what you looked at.",
        strong: true,
        files: Files::Read,
        engines: ["pi", "claude"],
    },
];

pub fn find(id: &str) -> Result<&'static Role, String> {
    let id = id.trim();
    ROLES.iter().find(|r| r.id == id).ok_or_else(|| format!("There is no role \"{id}\". The roles are: {}.", ROLES.map(|r| r.id).join(", ")))
}

/// Whether an engine can take work now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ready {
    Yes,
    /// The plan behind it is used up.
    Full,
    No,
}

fn title(engine: &str) -> &'static str {
    if engine == "pi" { "Pi" } else { "Claude" }
}

/// The automatic engine, and why it is not the first one of the role.
fn pick(role: &Role, ready: &dyn Fn(&str) -> Ready) -> (&'static str, String) {
    let [first, second] = role.engines;
    let a = ready(first);
    if a == Ready::Yes {
        return (first, String::new());
    }
    let b = ready(second);
    // With neither ready Claude is tried: it can work with a sign-in that the check does not know, and it names its problem itself.
    if b == Ready::Yes || (a == Ready::No && (b == Ready::Full || second == "claude")) {
        let why = if a == Ready::Full { "has almost nothing left of its plan" } else { "is not ready" };
        return (second, format!("{} {why}, so {} does this.", title(first), title(second)));
    }
    (first, String::new())
}

/// What the operator changed; an empty field is the default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Change {
    pub engine: String,
    pub claude_model: String,
    pub pi_model: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Uses {
    started: u64,
    failed: u64,
    tokens: Tokens,
    last_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    changes: BTreeMap<String, Change>,
    uses: BTreeMap<String, Uses>,
}

/// How a role starts, after the operator's changes and the caller's wishes.
#[derive(Debug, Default, PartialEq)]
pub struct Start {
    pub engine: String,
    pub model: String,
    pub note: String,
}

pub struct Roles {
    file: PathBuf,
    saved: Mutex<Saved>,
}

impl Roles {
    pub fn open(file: &Path) -> Self {
        let saved = match std::fs::read(file) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                // Never overwrite what could not be read.
                let _ = std::fs::rename(file, file.with_extension("json.unreadable"));
                crate::debuglog::log(&format!("[background] roles set aside: {e}"));
                Saved::default()
            }),
            Err(_) => Saved::default(),
        };
        Self { file: file.into(), saved: Mutex::new(saved) }
    }

    fn lock(&self) -> MutexGuard<'_, Saved> {
        self.saved.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Changes the file first, so what is shown is what is kept.
    fn edit(&self, f: impl FnOnce(&mut Saved)) -> Result<(), String> {
        let mut g = self.lock();
        let mut next = g.clone();
        f(&mut next);
        atomic_write(&self.file, &serde_json::to_vec(&next).map_err(|e| e.to_string())?)?;
        *g = next;
        Ok(())
    }

    /// What the operator saved for a role: its engine and models.
    pub fn change(&self, id: &str) -> Change {
        self.lock().changes.get(id).cloned().unwrap_or_default()
    }

    /// Roles whose saved built-in Pi model a custom default overrides (docs/prd-agent-model-providers.md §7.7, row 6).
    pub fn builtin_pi_models(&self) -> Vec<Value> {
        ROLES
            .iter()
            .filter_map(|r| {
                let c = self.change(r.id);
                let builtin = c.engine.is_empty() && !c.pi_model.is_empty() && !c.pi_model.starts_with("muya-");
                builtin.then(|| json!({"id": r.id, "name": r.name, "piModel": c.pi_model}))
            })
            .collect()
    }

    pub fn text(&self, role: &Role) -> String {
        Some(self.change(role.id).text).filter(|t| !t.is_empty()).unwrap_or_else(|| role.text.into())
    }

    /// `engine` and `model` are what the caller asked for; both may be empty.
    pub fn start(&self, role: &Role, engine: &str, model: &str, ready: &dyn Fn(&str) -> Ready) -> Start {
        let c = self.change(role.id);
        let (engine, note) = match (engine, model, c.engine.as_str()) {
            // A model without an engine names its engine: only Pi's have a provider in front.
            ("", m, _) if !m.is_empty() => (if m.contains('/') { "pi" } else { "claude" }.to_string(), String::new()),
            ("", _, "") => {
                let (e, note) = pick(role, ready);
                (e.to_string(), note)
            }
            ("", _, chosen) => (chosen.to_string(), String::new()),
            (asked, _, _) => (asked.to_string(), String::new()),
        };
        let own = if engine == "pi" { &c.pi_model } else { &c.claude_model };
        let model = match (model, own.as_str(), engine.as_str()) {
            ("", "", "pi") => "",
            ("", "", _) if role.strong => "opus",
            ("", "", _) => "sonnet",
            ("", own, _) => own,
            (asked, _, _) => asked,
        };
        Start { model: model.into(), engine, note }
    }

    /// Engine and model of a start: the table of docs/prd-agent-model-providers.md §7.7, the first row that fits.
    /// `engine` and `model` are what the start names; `ready` is asked only in row 10 with a role.
    pub fn choose(&self, role: Option<&Role>, engine: &str, model: &str, default: &DefaultModel, ready: &dyn Fn(&str) -> Ready) -> Result<Start, String> {
        let c = role.map(|r| self.change(r.id)).unwrap_or_default();
        let custom = |m: &str| m.starts_with("muya-");
        let start = |engine: &str, model: &str| Ok(Start { engine: engine.into(), model: model.into(), note: String::new() });
        if !model.is_empty() {
            let pi = custom(model) || (role.is_some() && model.contains('/'));
            let named = if !engine.is_empty() { engine } else if pi { "pi" } else { "claude" };
            return start(named, model);
        }
        if engine == "claude" || (engine.is_empty() && c.engine == "claude") {
            let own = match role {
                _ if !c.claude_model.is_empty() => &c.claude_model,
                Some(r) if r.strong => "opus",
                Some(_) => "sonnet",
                None => "",
            };
            return start("claude", own);
        }
        // A custom model of the role, or a model saved together with the engine Pi.
        if custom(&c.pi_model) || (c.engine == "pi" && !c.pi_model.is_empty()) {
            return start("pi", &c.pi_model);
        }
        match default {
            DefaultModel::Custom(d) => start("pi", d),
            DefaultModel::Lost => Err("Choose a default model under Agents › Configuration.".into()),
            DefaultModel::ChatGpt if engine == "pi" || c.engine == "pi" => start("pi", &c.pi_model),
            DefaultModel::ChatGpt => match role {
                Some(r) => Ok(self.start(r, "", "", ready)),
                None => start("claude", ""),
            },
        }
    }

    pub fn set(&self, id: &str, mut c: Change) -> Result<(), String> {
        let role = find(id)?;
        for f in [&mut c.engine, &mut c.claude_model, &mut c.pi_model, &mut c.text] {
            *f = f.trim().into();
        }
        if !["", "claude", "pi"].contains(&c.engine.as_str()) {
            return Err("The engine is claude or pi.".into());
        }
        if !super::manager::is_model(&c.claude_model) || !super::manager::is_model(&c.pi_model) {
            return Err("That is not a model name.".into());
        }
        if c.claude_model.starts_with("muya-") {
            return Err(super::manager::ONLY_PI.into());
        }
        if c.text.len() > 8000 {
            return Err("The instructions are too long (8000 characters at most).".into());
        }
        if c.text == role.text {
            c.text.clear();
        }
        self.edit(|s| {
            s.changes.remove(role.id);
            if c != Change::default() {
                s.changes.insert(role.id.into(), c);
            }
        })
    }

    /// Counts are a help, not a record: a failed write is only logged.
    fn count(&self, id: &str, f: impl FnOnce(&mut Uses)) {
        let r = self.edit(|s| f(s.uses.entry(id.into()).or_default()));
        if let Err(e) = r {
            crate::debuglog::log(&format!("[background] role count not saved: {e}"));
        }
    }

    pub fn started(&self, id: &str, now_ms: u64) {
        self.count(id, |u| {
            u.started += 1;
            u.last_ms = now_ms;
        });
    }

    pub fn used(&self, id: &str, more: Tokens, failed: bool) {
        if more != Tokens::default() || failed {
            self.count(id, |u| {
                u.tokens = u.tokens + more;
                u.failed += failed as u64;
            });
        }
    }

    pub fn list(&self) -> Vec<Value> {
        let g = self.lock();
        ROLES
            .iter()
            .map(|r| {
                let (c, u) = (g.changes.get(r.id).cloned().unwrap_or_default(), g.uses.get(r.id).cloned().unwrap_or_default());
                json!({
                    "id": r.id, "name": r.name, "description": r.description, "files": r.files, "engines": r.engines,
                    "claudeDefault": if r.strong { "opus" } else { "sonnet" },
                    "engine": c.engine, "claudeModel": c.claude_model, "piModel": c.pi_model,
                    "text": if c.text.is_empty() { r.text } else { &c.text },
                    "changed": c != Change::default(), "uses": u,
                })
            })
            .collect()
    }
}

/// The last commit in `cwd`. None = not a git folder, or one without a commit.
pub fn head(cwd: &str) -> Option<String> {
    let o = std::process::Command::new("/usr/bin/git").args(["rev-parse", "--verify", "HEAD"]).current_dir(cwd).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// The files in `cwd` that `wanted` takes, relative to it, each with a mark of its content. Git says what is not worth a look; without
/// git, hidden folders and the usual build products are left out. The home folder itself, and a folder with too many files, are
/// not looked through: nothing is reported then (macOS asks the user before a program reads Documents, Downloads or Library).
pub fn files(cwd: &str, home: Option<&std::path::Path>, wanted: impl Fn(&str) -> bool) -> BTreeMap<String, u64> {
    use std::hash::{Hash, Hasher};
    let git = std::process::Command::new("/usr/bin/git").args(["-c", "core.fsmonitor=false", "ls-files", "-z", "--cached", "--others", "--exclude-standard"]).current_dir(cwd).env("GIT_OPTIONAL_LOCKS", "0").output();
    let names: Vec<String> = match git {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).split('\0').filter(|n| !n.is_empty()).map(String::from).collect(),
        _ if home.is_some_and(|h| h.starts_with(cwd)) => vec![],
        _ => {
            let (mut out, mut open) = (vec![], vec![std::path::PathBuf::new()]);
            while let Some(dir) = open.pop() {
                for e in std::fs::read_dir(std::path::Path::new(cwd).join(&dir)).into_iter().flatten().flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let skip = name.starts_with('.') || ["node_modules", "target", "build", "dist", "__pycache__"].contains(&name.as_str());
                    match e.file_type() {
                        Ok(t) if t.is_dir() && !skip => open.push(dir.join(name)),
                        Ok(t) if t.is_file() && name != ".DS_Store" => out.push(dir.join(name).to_string_lossy().into_owned()),
                        _ => {}
                    }
                }
                if out.len() > 50_000 {
                    return BTreeMap::new();
                }
            }
            out
        }
    };
    let mark = |n: &str| {
        let path = std::path::Path::new(cwd).join(n);
        let m = std::fs::symlink_metadata(&path).ok()?;
        let mut h = std::hash::DefaultHasher::new();
        // Of a large file size and time have to do.
        match (m.is_file() && m.len() < 4 << 20).then(|| std::fs::read(&path)) {
            Some(Ok(b)) => b.hash(&mut h),
            _ => (m.len(), m.modified().ok()).hash(&mut h),
        }
        Some(h.finish())
    };
    names.into_iter().filter(|n| wanted(n)).filter_map(|n| mark(&n).map(|h| (n, h))).collect()
}

/// The files git tracks in `cwd` that differ from commit `base`, each with a mark of its content.
pub fn tracked(cwd: &str, base: &str) -> Option<BTreeMap<String, u64>> {
    use std::hash::{Hash, Hasher};
    let o = std::process::Command::new("/usr/bin/git")
        .args(["-c", "core.fsmonitor=false", "-c", "core.quotePath=false", "diff", base, "--no-ext-diff", "--no-textconv", "--no-color", "--no-renames", "--src-prefix=a/", "--dst-prefix=b/"])
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&o.stdout);
    Some(
        format!("\n{text}")
            .split("\ndiff --git ")
            .skip(1)
            .map(|part| {
                let head = part.lines().next().unwrap_or_default();
                let mut h = std::hash::DefaultHasher::new();
                part.trim_end().hash(&mut h);
                // Without renames both names are the same: "a/<name> b/<name>".
                (head.get(head.len() / 2 + 3..).unwrap_or(head).to_string(), h.finish())
            })
            .collect(),
    )
}

/// The files whose content differs between two looks.
pub fn touched(before: &BTreeMap<String, u64>, after: &BTreeMap<String, u64>) -> Vec<String> {
    let all: std::collections::BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    all.into_iter().filter(|f| before.get(*f) != after.get(*f)).take(20).cloned().collect()
}
