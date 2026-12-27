//! The model names an agent may give a background agent, read live from the installed engines: names in a tool
//! description go out of date. Nothing but the fields of a model is taken from an engine's answer.

use super::manager::is_model;
use super::pi_setup::{PiHome, PiSetup};
use super::shown;
use crate::schedules::kill_group;
use crate::spawn::{pipe_cloexec, spawn_cloexec, wait_timeout, Stdio};
use serde::Serialize;
use serde_json::{json, Value};
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// The list tool.
pub const TOOL: &str = "background_agent_models";
/// For the whole look at Claude Code.
const LOOK_LIMIT: Duration = Duration::from_secs(8);
/// Its one answer also holds commands and agents, so this is far more than a list needs.
const LOOK_BYTES: u64 = 1 << 20;
const KEEP: Duration = Duration::from_secs(10 * 60);
const MAX_CLAUDE: usize = 50;
const MAX_PI: usize = 200;
const UNREADABLE: &str = "Claude Code gave no model list. It may be too old; update it.";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeModel {
    /// As `model` takes it.
    pub model: String,
    pub name: String,
    pub description: String,
    /// The id behind an alias, as of now.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub full_id: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
}

/// How long a failure is kept, so that callers in a row do not each start an engine that just failed.
const FAILED_KEPT: Duration = Duration::from_secs(30);
/// How long the look at Claude Code's sign-in is kept: a change of it drops the list after this long at the most.
const STATUS_KEPT: Duration = Duration::from_secs(30);

type Look<T> = Arc<OnceLock<(Instant, Result<T, String>)>>;

/// The last look of one kind. Concurrent callers share it; another key, or its age, starts a new one.
struct Shared<K, T>(Mutex<Option<(K, Look<T>)>>);

impl<K, T: Clone> Shared<K, T> {
    const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// `fits` says whether the held key answers the asked one; `keep` how long an answer stands.
    fn get(&self, key: K, fits: impl Fn(&K, &K) -> bool, keep: impl Fn(&Result<T, String>) -> Duration, look: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        // Held only to pick the look, never while one runs.
        let held = {
            let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
            match slot.as_ref().filter(|(k, l)| fits(k, &key) && l.get().is_none_or(|(at, got)| at.elapsed() < keep(got))) {
                Some((_, l)) => l.clone(),
                None => {
                    let l: Look<T> = Arc::default();
                    *slot = Some((key, l.clone()));
                    l
                }
            }
        };
        held.get_or_init(|| {
            let got = look();
            (Instant::now(), got)
        })
        .1
        .clone()
    }
}

/// `real`, or what a test sets under `name`.
fn limit(name: &str, real: Duration) -> Duration {
    #[cfg(feature = "test-hooks")]
    for part in std::env::var("MUYA_TEST_MODEL_LIMITS").unwrap_or_default().split(',') {
        if let Some(ms) = part.split_once('=').filter(|(n, _)| n.trim() == name).and_then(|(_, v)| v.parse().ok()) {
            return Duration::from_millis(ms);
        }
    }
    let _ = name;
    real
}

fn kept<T>(good: Duration) -> impl Fn(&Result<T, String>) -> Duration {
    move |got| match got {
        Ok(_) => good,
        Err(_) => limit("list_failed_ms", FAILED_KEPT),
    }
}

fn number(of: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    of.hash(&mut h);
    h.finish()
}

/// A file as far as telling a change needs it.
fn stamp(path: &std::path::Path) -> (Option<u64>, Option<SystemTime>) {
    let meta = std::fs::metadata(path).ok();
    (meta.as_ref().map(|m| m.len()), meta.and_then(|m| m.modified().ok()))
}

/// What a list belongs to; anything else asks again.
#[derive(PartialEq)]
struct Of {
    bin: std::path::PathBuf,
    stamp: (Option<u64>, Option<SystemTime>),
    switch: bool,
    /// The sign-in fields, only as a number.
    fields: u64,
    /// What the sign-in status said, the account only as a number; None = the list was asked for without it.
    status: Option<String>,
}

fn sign_in(switch: bool, env: &[(String, String)]) -> (Option<super::claude::SignIn>, u64) {
    let sign = switch.then(|| super::claude::user_sign_in(env)).flatten();
    let fields = sign.as_ref().map_or(0, |s| number(s.parts()));
    (sign, fields)
}

/// The CLI a run would take. Finding it starts every `claude` there is, so the answer is shared and kept for a moment.
fn claude_bin() -> Result<String, String> {
    static BIN: Shared<(), String> = Shared::new();
    BIN.get((), |_, _| true, kept(limit("list_status_ms", STATUS_KEPT)), || {
        super::claude::find_bin().ok_or_else(|| match crate::agents::any_claude_bin() {
            Some(_) => "Claude Code is too old for background work. Update it.".into(),
            None => "Claude Code is not installed.".into(),
        })
    })
}

/// The list of the installed Claude Code. Concurrent callers share one look. None = it was not there within `wait`;
/// the look goes on and fills the cache.
pub fn claude_list(switch: bool, status: Option<String>, wait: Duration) -> Option<Result<Arc<Vec<ClaudeModel>>, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(cached(switch, status));
    });
    rx.recv_timeout(wait).ok()
}

fn cached(switch: bool, status: Option<String>) -> Result<Arc<Vec<ClaudeModel>>, String> {
    static LIST: Shared<Of, Arc<Vec<ClaudeModel>>> = Shared::new();
    let bin = claude_bin()?;
    let env = super::claude::own_session_env();
    let (sign, fields) = sign_in(switch, &env);
    let real = std::fs::canonicalize(&bin).unwrap_or_else(|_| bin.clone().into());
    let of = Of { stamp: stamp(&real), bin: real, switch, fields, status };
    let fits = |held: &Of, asked: &Of| {
        held.bin == asked.bin && held.stamp == asked.stamp && held.switch == asked.switch && held.fields == asked.fields && (asked.status.is_none() || held.status == asked.status)
    };
    LIST.get(of, fits, kept(KEEP), || look(&bin, env, sign).map(Arc::new))
}

/// What the sign-in status says, as far as the list depends on it, or why there is no list.
fn claude_status(switch: bool) -> Result<String, String> {
    static STATUS: Shared<(bool, u64), String> = Shared::new();
    let key = (switch, sign_in(switch, &super::claude::own_session_env()).1);
    STATUS.get(key, |a, b| a == b, kept(limit("list_status_ms", STATUS_KEPT)), || {
        let (status, account) = super::claude::connection_and_account(switch);
        if status["found"] == false {
            return Err(if status["bin"].is_string() { "Claude Code is too old for background work. Update it." } else { "Claude Code is not installed." }.into());
        }
        if status["signedIn"] == false {
            return Err("Claude Code is not signed in. Sign in on Muya's Agents page.".into());
        }
        Ok(format!("{}|{}|{}|{account}", status["signedIn"], status["method"], status["plan"]))
    })
}

/// Asks with the `initialize` control request, which needs no model. Own process group, no settings, hooks, plugins or
/// MCP servers of the user or a project; the process is always ended and reaped.
fn look(bin: &str, env: Vec<(String, String)>, sign: Option<super::claude::SignIn>) -> Result<Vec<ClaudeModel>, String> {
    let mut argv: Vec<String> = [bin, "-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose",
        "--strict-mcp-config", "--setting-sources", "", "--tools", ""].map(String::from).to_vec();
    // The file is private and gone when this returns, as in the status look.
    let (env, file) = match &sign {
        Some(sign) => (sign.over(env), sign.helper_file("models-")),
        None => (env, None),
    };
    if let Some(file) = &file {
        argv.extend(["--settings".into(), file.path().to_string_lossy().into_owned()]);
    }
    let failed = |_| "Claude Code could not be started.".to_string();
    let ((in_r, in_w), (out_r, out_w)) = (pipe_cloexec().map_err(failed)?, pipe_cloexec().map_err(failed)?);
    // SAFETY: all four descriptors are fresh from pipe_cloexec and get exactly one owner.
    let (in_r, mut in_w, out_r, out_w) = unsafe { (File::from_raw_fd(in_r), File::from_raw_fd(in_w), File::from_raw_fd(out_r), File::from_raw_fd(out_w)) };
    let pid = spawn_cloexec(&argv, Some("/"), &env, [Stdio::Fd(in_r.as_raw_fd()), Stdio::Fd(out_w.as_raw_fd()), Stdio::Null], true).map_err(failed)?;
    drop((in_r, out_w));
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out_r.take(LOOK_BYTES)).split(b'\n').map_while(Result::ok) {
            let Ok(mut v) = serde_json::from_slice::<Value>(&line) else { continue };
            if v["type"] == "control_response" && v["response"]["request_id"] == "muya-models" {
                // Only the models leave this thread: the rest names the account.
                let _ = tx.send(v["response"]["response"]["models"].take());
                return;
            }
        }
    });
    let _ = in_w.write_all(b"{\"type\":\"control_request\",\"request_id\":\"muya-models\",\"request\":{\"subtype\":\"initialize\"}}\n");
    let answer = rx.recv_timeout(LOOK_LIMIT);
    drop(in_w);
    kill_group(pid, libc::SIGTERM);
    let gone = wait_timeout(pid, Some(Duration::from_millis(500))).is_some();
    // Also what it started and left behind.
    kill_group(pid, libc::SIGKILL);
    if !gone {
        let _ = wait_timeout(pid, None);
    }
    let models = answer.map_err(|e| match e {
        std::sync::mpsc::RecvTimeoutError::Timeout => "Claude Code did not answer in time.".to_string(),
        std::sync::mpsc::RecvTimeoutError::Disconnected => UNREADABLE.to_string(),
    })?;
    let list = claude_models(&models);
    if list.is_empty() { Err(UNREADABLE.into()) } else { Ok(list) }
}

fn claude_models(models: &Value) -> Vec<ClaudeModel> {
    let text = |m: &Value, k: &str| m[k].as_str().unwrap_or_default().to_string();
    let name_of = |m: &Value, k: &str| Some(text(m, k)).filter(|n| !n.is_empty() && is_model(n));
    models
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let model = name_of(m, "value")?;
            Some(ClaudeModel {
                default: model == "default",
                name: shown(&text(m, "displayName"), 60),
                description: shown(&text(m, "description"), 160),
                full_id: name_of(m, "resolvedModel").unwrap_or_default(),
                model,
            })
        })
        .take(MAX_CLAUDE)
        .collect()
}

/// Claude's part of the tool's answer.
fn claude_part(switch: bool) -> Value {
    let error = |why: &str| json!({ "error": why });
    let seen = match claude_status(switch) {
        Ok(seen) => seen,
        Err(why) => return error(&why),
    };
    match claude_list(switch, Some(seen), LOOK_LIMIT + Duration::from_secs(2)) {
        Some(Ok(models)) => json!({ "models": *models }),
        Some(Err(why)) => error(&why),
        None => error("Claude Code did not answer in time."),
    }
}

/// What Pi's list depends on, only as a number: the installed Pi, its sign-ins and models, the hidden names and the
/// providers. The two files can hold keys.
fn pi_state(home: &PiHome, hidden: &[String], providers: u64) -> u64 {
    let agent = home.root().join("agent");
    let files = ["auth.json", "models.json"].map(|name| std::fs::read(agent.join(name)).unwrap_or_default());
    number((home.root(), stamp(&home.cli()), files, hidden, providers))
}

/// Pi's usable models, kept as long as Claude's; concurrent callers share one look.
fn pi_list(home: &PiHome, hidden: &[String], providers: u64) -> Result<Arc<Vec<Value>>, String> {
    static LIST: Shared<u64, Arc<Vec<Value>>> = Shared::new();
    let keep = |got: &Result<Arc<Vec<Value>>, String>| match got {
        Ok(all) if !all.is_empty() => limit("list_pi_ms", KEEP),
        _ => limit("list_failed_ms", FAILED_KEPT),
    };
    LIST.get(pi_state(home, hidden, providers), |a, b| a == b, keep, || PiSetup::new(home.clone(), || {}).models_without(hidden).map(Arc::new))
}

/// Pi's part where Pi itself has no model. The operator's providers run with Pi too, so it is an error only while the
/// caller can use none of them; `providers` is that caller's own list.
pub(super) fn without_own_models(providers: &Value, default: Option<&str>) -> Value {
    if !providers.as_array().is_some_and(|all| all.iter().any(|p| p["state"] == "ready")) {
        return json!({"error": "Pi has no sign-in or key yet. Sign in on Muya's Agents page."});
    }
    json!({
        "models": [],
        "default": default.unwrap_or("none: name a `model`"),
        "note": "Pi has no sign-in of its own. The models of the entries under `providers` with the state \"ready\" work: give one as `model` with engine pi.",
    })
}

/// Pi's part: the names exactly as `model` takes them. No names: `without_own_models` says what that means.
fn pi_part(home: &PiHome, hidden: &[String], providers: u64, default: &str) -> Value {
    let all = match pi_list(home, hidden, providers) {
        Ok(all) => all,
        Err(why) => return json!({ "error": shown(&why, 300) }),
    };
    let models: Vec<Value> = all
        .iter()
        .filter_map(|m| {
            let id = m["id"].as_str().filter(|id| is_model(id))?;
            Some(json!({"model": id, "name": shown(m["name"].as_str().unwrap_or_default(), 60)}))
        })
        .collect();
    let more = models.len().saturating_sub(MAX_PI);
    let mut part = json!({"models": models.into_iter().take(MAX_PI).collect::<Vec<_>>(), "default": default});
    if more > 0 {
        part["notShown"] = more.into();
    }
    part
}

/// Both engines at once, so that a slow one does not add to the other. `engine` empty = both.
pub(super) fn answer(engine: &str, claude_switch: bool, pi: &PiHome, hidden: &[String], providers: u64, pi_default: &str) -> Value {
    std::thread::scope(|s| {
        let claude = (engine != "pi").then(|| s.spawn(move || claude_part(claude_switch)));
        let pi = (engine != "claude").then(|| s.spawn(move || pi_part(pi, hidden, providers, pi_default)));
        let mut out = json!({});
        for (name, part) in [("claude", claude), ("pi", pi)] {
            if let Some(part) = part {
                out[name] = part.join().unwrap_or_else(|_| json!({"error": "Muya could not read this list."}));
            }
        }
        out
    })
}

/// What a start says about a Claude model that is not listed. Such a name may still work: full ids are not listed.
pub(super) fn unlisted_note(switch: bool, model: &str) -> Option<String> {
    let list = claude_list(switch, None, Duration::from_secs(1))?.ok()?;
    let base = model.split('[').next().unwrap_or(model);
    let listed = list.iter().any(|m| [&m.model, &m.full_id].into_iter().any(|n| n == model || n == base));
    (!listed).then(|| format!("\"{model}\" is not in Claude Code's model list; it was started as given. {TOOL} has the list."))
}

/// What the error of a refused Claude model adds to the engine's own sentence.
pub(super) fn refused_hint(switch: bool) -> String {
    let names = claude_list(switch, None, LOOK_LIMIT).and_then(Result::ok).map(|list| {
        let names: Vec<&str> = list.iter().map(|m| m.model.as_str()).take(12).collect();
        shown(&names.join(", "), 200)
    });
    match names {
        Some(names) => format!("Valid names include: {names}. Start a new agent with one of them or without `model`; {TOOL} has the list."),
        None => format!("Call {TOOL} for the valid names, or start a new agent without `model`."),
    }
}

/// Why Pi would refuse `model`: its provider has no sign-in or key. Its files are looked at first; Pi is asked only when
/// they do not settle it, and a Pi that cannot answer refuses nothing.
pub(super) fn pi_refusal(home: &PiHome, hidden: &[String], providers: u64, model: &str) -> Option<String> {
    let provider = model.split_once('/').map(|(p, _)| p);
    // A thinking level may follow the name.
    let base = model.rsplit_once(':').map_or(model, |(m, _)| m);
    if home.knows(provider, model, base) {
        return None;
    }
    let all = pi_list(home, hidden, providers).ok()?;
    let found = all.iter().filter_map(|m| m["id"].as_str()).any(|id| match provider {
        Some(p) => id.split_once('/').is_some_and(|(of, _)| of == p),
        None => id.split_once('/').is_some_and(|(_, id)| id == model || id == base),
    });
    let help = format!("Call {TOOL} for the names that work, or leave `model` out.");
    (!found).then(|| match provider {
        Some(p) => format!("Pi has no sign-in or key for \"{p}\", so the agent was not started. {help}"),
        None => format!("Pi has no signed-in provider with a model \"{model}\" (a Pi model is named provider/model), so the agent was not started. {help}"),
    })
}
