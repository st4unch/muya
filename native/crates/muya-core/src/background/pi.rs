//! The Pi engine: the pinned `pi` in `--mode rpc`, with Muya's own permission gate (`pi/gate.js`).
//!
//! Pi never asks by itself. So no task is sent before the gate has reported in, and an agent whose gate stays silent is ended.
//! Its settings, sign-in and conversations live in Muya's own folder; the user's `~/.pi` and `~/.codex` are not read.

use super::pi_setup::PiHome;
use super::worker::{cut, instructions, uuid, Core, Engine, Launch, Protocol, MAX_REPLY};
use super::manager::Wanted;
use super::roles::Files;
use super::{Ask, Permission, State, Tokens};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

const LIMITS: &str = "Shell commands run in a sandbox: they can write only in the current folder and $TMPDIR, and they have no network. \
If a command the task needs fails for that reason, run that one command with bash_outside; the operator may have to allow it.";
const CLOSED: &str = "Shell commands run in a sandbox: they can read the folder but write only in $TMPDIR, and they have no network.";
const NO_GATE: &str = "Pi started without Muya's permission check, so Muya ended it.";

#[derive(Debug, Clone)]
pub struct Spec {
    /// `node <cli.js>`.
    pub command: Vec<String>,
    pub home: PiHome,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    /// `provider/model`; empty = the default ChatGPT model.
    pub model: String,
    /// Load the AGENTS.md and CLAUDE.md files of the folder.
    pub project_rules: bool,
    pub permission: Permission,
    /// The text of its role; empty = none.
    pub role_text: String,
    pub files: Files,
    /// How long the model thinks; empty = Pi's default.
    pub thinking: String,
    pub gate_limit: Duration,
    /// Some of Muya's tools are attached.
    pub tools: bool,
}

impl Spec {
    pub fn for_user(home: PiHome, w: &Wanted) -> Result<Self, String> {
        let command = home.command()?;
        if w.model.trim().is_empty() && !home.signed_in() {
            return Err("Pi is not signed in. Sign in with ChatGPT on the Agents page first.".into());
        }
        check_folder(std::env::var("HOME").unwrap_or_default().as_ref(), w)?;
        home.write_config()?;
        if w.tools {
            home.write_mcp(&super::worker::muya_server()?)?;
        }
        let env = home.env(&command[0]);
        let w = w.clone();
        Ok(Self { tools: w.tools, command, home, cwd: w.cwd, env, model: w.model, project_rules: w.project_rules, permission: w.permission, role_text: w.role_text, files: w.files, thinking: w.thinking, gate_limit: Duration::from_secs(30) })
    }

    /// An agent that only reads always runs in the sandbox.
    fn mode(&self) -> Permission {
        if self.files == Files::Read { Permission::Auto } else { self.permission }
    }
}

/// Why an agent like `w` cannot work in its folder.
pub fn check_folder(user: &Path, w: &Wanted) -> Result<(), String> {
    if w.permission != Permission::Bypass && super::sandbox::holds_secrets(user, w.cwd.as_ref()) {
        return Err("Pi cannot work in this folder, because your sign-ins are in it. Choose a project folder.".into());
    }
    if (w.permission == Permission::Auto || w.files == Files::Read) && super::sandbox::in_secrets(user, w.cwd.as_ref()) {
        return Err("Pi cannot work in this folder, because its sandbox closes places with sign-ins and private data. Choose a project folder.".into());
    }
    Ok(())
}

/// The argv after the binary. The task is never here: it goes over stdin.
pub fn args(spec: &Spec, session_id: &str) -> Vec<String> {
    let path = |p: std::path::PathBuf| p.to_string_lossy().into_owned();
    // Pi would download these two when they are missing; without them the agent uses its shell.
    let on_path = |bin: &str| {
        let dirs = spec.env.iter().find(|(k, _)| k == "PATH").map(|(_, v)| v.as_str()).unwrap_or_default();
        std::env::split_paths(dirs).any(|d| d.join(bin).is_file())
    };
    let (boxed, closed) = (spec.mode() == Permission::Auto, spec.files == Files::Read);
    let mut tools = vec!["read", "bash"];
    if spec.files == Files::Change {
        tools.extend(["edit", "write"]);
    }
    tools.push("ls");
    tools.extend((boxed && !closed).then_some("bash_outside"));
    tools.extend(on_path("rg").then_some("grep"));
    tools.extend(on_path("fd").then_some("find"));
    // Pi leaves out MCP tools that are not named here.
    tools.extend(spec.tools.then_some("mcp__muya__*"));
    let mut a: Vec<String> = ["--mode", "rpc", "--no-skills", "--no-prompt-templates", "--no-themes", "--no-approve", "--offline"].map(String::from).to_vec();
    // Pi's MCP client is one of its own extensions, which --no-extensions leaves out as well. Without that flag nothing foreign is
    // loaded either: Muya's Pi folder holds no extensions, and --no-approve keeps those of the project out.
    if !spec.tools {
        a.extend(["--no-extensions", "--no-mcp"].map(String::from));
    }
    a.extend(["--extension".into(), path(spec.home.gate())]);
    a.extend(["--session-dir".into(), path(spec.home.sessions()), "--session-id".into(), session_id.into()]);
    a.extend(["--tools".into(), tools.join(",")]);
    a.extend(["--system-prompt".into(), match (closed, boxed) {
        (true, _) => format!("{} {CLOSED}", instructions(&spec.role_text)),
        (_, true) => format!("{} {LIMITS}", instructions(&spec.role_text)),
        _ => instructions(&spec.role_text),
    }]);
    if !spec.project_rules {
        a.push("--no-context-files".into());
    }
    if !spec.model.trim().is_empty() {
        a.extend(["--model".into(), spec.model.trim().into()]);
    }
    if !spec.thinking.is_empty() {
        a.extend(["--thinking".into(), spec.thinking.clone()]);
    }
    a
}

impl Engine for Spec {
    /// Pi opens an existing conversation and creates a new one with the same flag.
    fn launch(&self, session_id: &str, _resume: bool) -> Launch {
        let mut argv = self.command.clone();
        argv.extend(args(self, session_id));
        let mut env = self.env.clone();
        env.retain(|(k, _)| !k.starts_with("MUYA_SANDBOX"));
        env.retain(|(k, _)| k != "MUYA_PERMISSION");
        let mode = serde_json::to_value(self.mode()).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
        env.push(("MUYA_PERMISSION".into(), mode));
        if self.mode() == Permission::Auto {
            let home = env.iter().find(|(k, _)| k == "HOME").map(|(_, v)| v.clone()).or_else(|| std::env::var("HOME").ok()).unwrap_or_default();
            let text = super::sandbox::profile(home.as_ref(), self.cwd.as_ref(), self.home.root(), &self.home.tmp(), self.files != Files::Read);
            env.push(("MUYA_SANDBOX".into(), text));
            env.push(("MUYA_SANDBOX_TMP".into(), self.home.tmp().to_string_lossy().into_owned()));
        }
        Launch {
            label: "Pi",
            argv,
            cwd: self.cwd.clone(),
            env,
            protocol: Box::new(Rpc::default()),
            must_be_ready: Some((self.gate_limit, NO_GATE)),
        }
    }
}

#[derive(Default)]
struct Rpc {
    /// Messages that wait for the gate.
    held: Vec<String>,
    /// Messages Pi has not acknowledged.
    sent: HashSet<String>,
    /// Messages Pi has taken but the model has not read.
    queued: usize,
    running: bool,
    error: Option<String>,
}

impl Rpc {
    fn prompt(&mut self, core: &Core, text: &str) -> Result<(), String> {
        let id = uuid();
        // `steer` only matters while a turn runs; without it Pi would refuse the message then.
        core.write(&json!({"id": id, "type": "prompt", "message": text, "streamingBehavior": "steer"}))?;
        self.sent.insert(id);
        Ok(())
    }

    fn update(&self, core: &mut Core) {
        core.snap.unread = self.held.len() + self.sent.len() + self.queued;
        if core.ready {
            core.snap.state = if self.running || !self.sent.is_empty() { State::Working } else { State::Idle };
        }
        if core.snap.state == State::Idle {
            core.snap.asks.clear();
            core.snap.error = self.error.clone();
        }
    }

    fn on_ui(&mut self, core: &mut Core, v: &Value) {
        let id = v["id"].as_str().unwrap_or_default();
        match v["method"].as_str().unwrap_or_default() {
            "setStatus" if v["statusKey"] == "muya-gate" && v["statusText"] == "ready" => {
                core.ready = true;
                for text in std::mem::take(&mut self.held) {
                    let _ = self.prompt(core, &text);
                }
            }
            "confirm" if v["title"] == "muya-ask" => {
                let q: Value = v["message"].as_str().and_then(|m| serde_json::from_str(m).ok()).unwrap_or_default();
                core.snap.asks.push(Ask {
                    id: id.into(),
                    tool: q["tool"].as_str().unwrap_or("a tool").into(),
                    description: String::new(),
                    input: q["input"].clone(),
                });
            }
            "select" | "confirm" | "input" | "editor" => {
                let _ = core.write(&json!({"type": "extension_ui_response", "id": id, "cancelled": true}));
            }
            _ => {}
        }
    }
}

impl Protocol for Rpc {
    fn on_line(&mut self, core: &mut Core, v: &Value) {
        match v["type"].as_str().unwrap_or_default() {
            "extension_ui_request" => self.on_ui(core, v),
            "extension_error" if !core.ready => core.fail(NO_GATE),
            "response" if v["command"] == "prompt" => {
                if !self.sent.remove(v["id"].as_str().unwrap_or_default()) {
                    return;
                }
                if v["success"] == true {
                    core.snap.has_history = true;
                    self.running |= v["data"]["disposition"] == "started";
                } else {
                    // The first line says it; the rest are paths into Pi's own documentation.
                    let why = v["error"].as_str().unwrap_or_default().lines().next().unwrap_or_default();
                    self.error = Some(if why.is_empty() { "Pi refused the message.".into() } else { cut(why, 500) });
                }
            }
            "queue_update" => self.queued = v["steering"].as_array().map_or(0, Vec::len),
            "agent_start" => self.running = true,
            "message_end" if v["message"]["role"] == "assistant" => {
                let m = &v["message"];
                let text: Vec<&str> = m["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect();
                if !text.is_empty() {
                    core.snap.last_reply = cut(&text.join("\n"), MAX_REPLY);
                }
                let n = |k: &str| m["usage"][k].as_u64().unwrap_or(0);
                core.snap.tokens = core.snap.tokens + Tokens { read: n("input") + n("cacheRead") + n("cacheWrite"), cached: n("cacheRead"), written: n("output") };
                self.error = (m["stopReason"] == "error").then(|| explain(m["errorMessage"].as_str().unwrap_or("The model gave an error.")));
            }
            "agent_settled" => {
                self.running = false;
                self.queued = 0;
            }
            _ => return,
        }
        self.update(core);
    }

    fn send(&mut self, core: &mut Core, text: &str) -> Result<(), String> {
        if core.ready {
            self.prompt(core, text)?;
        } else if core.is_open() {
            self.held.push(text.into());
        } else {
            return Err("This agent is closed.".into());
        }
        self.error = None;
        self.update(core);
        Ok(())
    }

    /// Queued messages go too: Pi would start the next turn with them.
    fn stop(&mut self, core: &mut Core) -> Result<(), String> {
        self.held.clear();
        core.write(&json!({"type": "clear_queue"}))?;
        core.write(&json!({"type": "abort"}))?;
        self.update(core);
        Ok(())
    }

    fn answer(&mut self, core: &mut Core, ask: &Ask, allow: bool) -> Result<(), String> {
        core.write(&json!({"type": "extension_ui_response", "id": ask.id, "confirmed": allow}))
    }
}

/// OpenAI's text for a used-up plan suggests an API key and does not say that every app has its own weekly share.
fn explain(error: &str) -> String {
    let e = error.to_lowercase();
    if e.contains("subscription_sharing_usage_limit_exceeded") || e.contains("subscription sharing usage limit") {
        return "Your ChatGPT plan has no usage left for this app. Look at ChatGPT > Settings > Usage: either the plan's own limit is reached, or this app's limit under App limits. Signing in again does not help.".into();
    }
    cut(error, 500)
}
