//! The model names an agent may give a background agent, read live from the installed engines: names in a tool
//! description go out of date. Nothing but the fields of a model is taken from an engine's answer.

use super::manager::is_model;
use super::pi_setup::{PiHome, PiSetup};
use super::shown;
use crate::schedules::{kill_group, login_env};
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

type List = Result<(Instant, Arc<Vec<ClaudeModel>>), String>;

/// What a list belongs to; anything else asks again.
#[derive(PartialEq)]
struct Of {
    bin: std::path::PathBuf,
    len: u64,
    changed: Option<SystemTime>,
    switch: bool,
    /// The sign-in fields, only as a number.
    fields: u64,
}

struct Slot {
    of: Of,
    /// What the sign-in status said; None = the list was asked for without it.
    status: Option<String>,
    list: Arc<OnceLock<List>>,
}

/// The list of the installed Claude Code. Concurrent callers share one look, and only a good list is kept. None = it
/// was not there within `wait`; the look goes on and fills the cache.
pub fn claude_list(switch: bool, status: Option<String>, wait: Duration) -> Option<Result<Arc<Vec<ClaudeModel>>, String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(cached(switch, status));
    });
    rx.recv_timeout(wait).ok()
}

fn cached(switch: bool, status: Option<String>) -> Result<Arc<Vec<ClaudeModel>>, String> {
    static SLOT: Mutex<Option<Slot>> = Mutex::new(None);
    let Some(bin) = super::claude::find_bin() else {
        return Err(match crate::agents::any_claude_bin() {
            Some(_) => "Claude Code is too old for background work. Update it.".into(),
            None => "Claude Code is not installed.".into(),
        });
    };
    let env = super::claude::own_session_env();
    let meta = std::fs::metadata(&bin).ok();
    let sign = switch.then(|| super::claude::user_sign_in(&env)).flatten();
    let of = Of {
        bin: std::fs::canonicalize(&bin).unwrap_or_else(|_| bin.clone().into()),
        len: meta.as_ref().map_or(0, |m| m.len()),
        changed: meta.and_then(|m| m.modified().ok()),
        switch,
        fields: sign.as_ref().map_or(0, |s| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            s.parts().hash(&mut h);
            h.finish()
        }),
    };
    // Held only to pick the look, never while one runs.
    let list = {
        let mut slot = SLOT.lock().unwrap_or_else(|e| e.into_inner());
        let usable = slot.as_ref().filter(|s| {
            s.of == of
                && (status.is_none() || s.status == status)
                && s.list.get().is_none_or(|l| l.as_ref().is_ok_and(|(at, _)| at.elapsed() < KEEP))
        });
        match usable {
            Some(s) => s.list.clone(),
            None => {
                let list: Arc<OnceLock<List>> = Arc::default();
                *slot = Some(Slot { of, status, list: list.clone() });
                list
            }
        }
    };
    list.get_or_init(|| look(&bin, env, sign).map(|all| (Instant::now(), Arc::new(all)))).clone().map(|(_, all)| all)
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
    let status = super::claude::connection_with(switch);
    let error = |why: &str| json!({ "error": why });
    if status["found"] == false {
        return error(if status["bin"].is_string() { "Claude Code is too old for background work. Update it." } else { "Claude Code is not installed." });
    }
    if status["signedIn"] == false {
        return error("Claude Code is not signed in. Sign in on Muya's Agents page.");
    }
    let seen = format!("{}|{}|{}", status["signedIn"], status["method"], status["plan"]);
    match claude_list(switch, Some(seen), LOOK_LIMIT + Duration::from_secs(2)) {
        Some(Ok(models)) => json!({ "models": *models }),
        Some(Err(why)) => error(&why),
        None => error("Claude Code did not answer in time."),
    }
}

fn pi_list(home: &PiHome, hidden: &[String]) -> Result<Vec<Value>, String> {
    PiSetup::new(home.clone(), || {}).models_without(hidden)
}

/// Pi's part: the names exactly as `model` takes them.
fn pi_part(home: &PiHome, hidden: &[String], default: &str) -> Value {
    let all = match pi_list(home, hidden) {
        Ok(all) if all.is_empty() => return json!({"error": "Pi has no sign-in or key yet. Sign in on Muya's Agents page."}),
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
pub(super) fn answer(engine: &str, claude_switch: bool, pi: &PiHome, hidden: &[String], pi_default: &str) -> Value {
    std::thread::scope(|s| {
        let claude = (engine != "pi").then(|| s.spawn(move || claude_part(claude_switch)));
        let pi = (engine != "claude").then(|| s.spawn(move || pi_part(pi, hidden, pi_default)));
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
pub(super) fn pi_refusal(home: &PiHome, hidden: &[String], model: &str) -> Option<String> {
    let provider = model.split_once('/').map(|(p, _)| p);
    // A thinking level may follow the name.
    let base = model.rsplit_once(':').map_or(model, |(m, _)| m);
    if home.knows(provider, model, base) {
        return None;
    }
    let all = pi_list(home, hidden).ok()?;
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
