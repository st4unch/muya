//! The Pi engine: the pinned `pi` in `--mode rpc`, with Muya's own permission gate (`pi/gate.js`).
//!
//! Pi never asks by itself. So no task is sent before the gate has reported in, and an agent whose gate stays silent is ended.
//! Its settings, sign-in and conversations live in Muya's own folder; the user's `~/.pi` and `~/.codex` are not read.

use super::model_proxy::Grant;
use super::pi_setup::{own_node, PiHome};
use super::worker::{cut, cut_middle, instructions, uuid, Core, Engine, Launch, OnSpawn, Protocol, MAX_REPLY};
use super::manager::Wanted;
use super::roles::Files;
use super::{Ask, Permission, State, Tokens};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const LIMITS: &str = "Shell commands run in a sandbox: they can write only in the current folder and $TMPDIR, and they have no network. \
If a command the task needs fails for that reason, run that one command with bash_outside; the operator may have to allow it.";
const CLOSED: &str = "Shell commands run in a sandbox: they can read the folder but write only in $TMPDIR, and they have no network.";
const NO_GATE: &str = "Pi started without Muya's permission check, so Muya ended it.";
const OTHER_MODEL: &str = "Pi chose another model than the one asked for.";
const NO_STATE: &str = "Pi did not say which model it uses.";

/// The access of one run. Revoking takes the grant, so every holder sees it gone.
pub struct RunGrant(Mutex<Option<Grant>>);

impl RunGrant {
    /// A process that cannot be bound, because it is gone already, gets no access.
    fn bind(&self, pid: i32) {
        if let Some(grant) = self.0.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = grant.bind(pid);
        }
    }

    /// The operator took the access away while the run went on: a lock of the store, or a provider switched off.
    pub fn ended(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|grant| grant.ended().is_some())
    }

    pub fn revoke(&self) {
        let grant = self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        drop(grant);
    }
}

/// What a run of a custom model is given (docs/prd-agent-model-providers.md §7.3, §7.7).
#[derive(Clone)]
pub struct ModelAccess {
    pub grant: Arc<RunGrant>,
    socket: PathBuf,
    /// What `get_state` must answer: the provider, the model and its format.
    provider: String,
    model: String,
    api: String,
    state_limit: Duration,
    /// Set for the start: Node takes `--disable-sigusr1`.
    no_debugger: bool,
}

impl std::fmt::Debug for ModelAccess {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "ModelAccess({}/{})", self.provider, self.model)
    }
}

impl ModelAccess {
    pub fn new(grant: Grant, socket: &Path, provider: &str, model: &str, api: &str) -> Self {
        #[allow(unused_mut)]
        let mut state_limit = Duration::from_secs(10);
        #[cfg(feature = "test-hooks")]
        for part in std::env::var("MUYA_TEST_MODEL_LIMITS").unwrap_or_default().split(',') {
            if let Some(ms) = part.trim().strip_prefix("state_ms=").and_then(|v| v.parse().ok()) {
                state_limit = Duration::from_millis(ms);
            }
        }
        Self {
            grant: Arc::new(RunGrant(Mutex::new(Some(grant)))),
            socket: socket.into(),
            provider: provider.into(),
            model: model.into(),
            api: api.into(),
            state_limit,
            no_debugger: false,
        }
    }

    fn base_url(&self) -> String {
        format!("https://muya.invalid/m/{}", self.provider)
    }
}

/// Pi reads `no_proxy` and, only if that is missing, `NO_PROXY`: the list that counts, with Muya's name, in both.
fn except_model_host(env: &mut Vec<(String, String)>) {
    let of = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let list = of("no_proxy").or_else(|| of("NO_PROXY")).unwrap_or_default();
    let list = if list.trim().is_empty() { "muya.invalid".into() } else { format!("{list},muya.invalid") };
    env.retain(|(k, _)| k != "no_proxy" && k != "NO_PROXY");
    env.push(("no_proxy".into(), list.clone()));
    env.push(("NO_PROXY".into(), list));
}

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
    /// For a run of a custom model.
    pub access: Option<ModelAccess>,
}

impl Spec {
    pub fn for_user(home: PiHome, w: &Wanted) -> Result<Self, String> {
        Self::for_user_without(home, w, Vec::new())
    }

    /// `hidden`: more names of the login shell that the run does not get.
    pub(super) fn for_user_without(home: PiHome, w: &Wanted, mut hidden: Vec<String>) -> Result<Self, String> {
        let mut command = home.command()?;
        if w.model.trim().is_empty() && !home.signed_in() {
            return Err("Pi is not signed in. Sign in with ChatGPT on the Agents page first.".into());
        }
        check_folder(std::env::var("HOME").unwrap_or_default().as_ref(), w)?;
        home.write_config()?;
        if w.tools {
            home.write_mcp(&super::worker::muya_server()?)?;
        }
        let mut access = w.access.clone();
        if let Some(providers) = &w.providers {
            // A file that cannot be read stops only a run that needs it.
            let kept = home.write_models(|| providers.pi_models());
            if access.is_some() {
                kept?;
            }
            hidden.extend(providers.hidden_env());
        }
        let mut env = home.env_without(&command[0], &hidden);
        if let Some(access) = &mut access {
            (command[0], access.no_debugger) = own_node(&command[0], &env);
            home.write_model_fetch()?;
            env.retain(|(k, _)| k != "MUYA_MODEL_SOCKET" && k != "MUYA_MODEL_RUN");
            env.push(("MUYA_MODEL_SOCKET".into(), access.socket.to_string_lossy().into_owned()));
            env.push(("MUYA_MODEL_RUN".into(), "1".into()));
            except_model_host(&mut env);
        }
        let w = w.clone();
        Ok(Self { access, tools: w.tools, command, home, cwd: w.cwd, env, model: w.model, project_rules: w.project_rules, permission: w.permission, role_text: w.role_text, files: w.files, thinking: w.thinking, gate_limit: Duration::from_secs(30) })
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
    if spec.access.is_some() {
        a.extend(["--extension".into(), path(spec.home.model_fetch())]);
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
        if self.access.as_ref().is_some_and(|a| a.no_debugger) {
            argv.insert(1, "--disable-sigusr1".into());
        }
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
            protocol: Box::new(Rpc { expect: self.access.clone(), ..Default::default() }),
            must_be_ready: Some((self.gate_limit, NO_GATE)),
            on_spawn: self.access.as_ref().map(|a| {
                let grant = a.grant.clone();
                Box::new(move |pid| grant.bind(pid)) as OnSpawn
            }),
            keep: None,
            refused: None,
        }
    }
}

#[derive(Default)]
struct Rpc {
    /// For a custom model: asked after the gate and before the first task.
    expect: Option<ModelAccess>,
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

    fn begin(&mut self, core: &mut Core) {
        core.ready = true;
        for text in std::mem::take(&mut self.held) {
            let _ = self.prompt(core, &text);
        }
    }

    /// Whether Pi's answer names exactly what Muya wrote for it.
    fn on_state(&mut self, core: &mut Core, v: &Value) {
        let Some(e) = &self.expect else { return };
        let m = &v["data"]["model"];
        let same = v["success"] == true && m["provider"] == e.provider && m["id"] == e.model && m["api"] == e.api && m["baseUrl"] == e.base_url();
        if same {
            self.begin(core);
        } else {
            core.fail(OTHER_MODEL);
        }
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
            "setStatus" if v["statusKey"] == "muya-gate" && v["statusText"] == "ready" => match &self.expect {
                Some(expect) if !core.ready => {
                    core.next_step = Some((expect.state_limit, NO_STATE));
                    let _ = core.write(&json!({"id": "muya-state", "type": "get_state"}));
                }
                _ => self.begin(core),
            },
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
            "response" if v["command"] == "get_state" && v["id"] == "muya-state" && !core.ready => self.on_state(core, v),
            "queue_update" => self.queued = v["steering"].as_array().map_or(0, Vec::len),
            "agent_start" => self.running = true,
            "message_end" if v["message"]["role"] == "assistant" => {
                let m = &v["message"];
                let text: Vec<&str> = m["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect();
                if !text.is_empty() {
                    core.snap.last_reply = cut_middle(&text.join("\n"), MAX_REPLY);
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
