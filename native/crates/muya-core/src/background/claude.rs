//! The Claude engine: the installed, unmodified `claude` in `-p` mode with stream-json both ways.
//! It signs in by itself; Muya never sees a credential.
//!
//! Every message carries a uuid and `--replay-user-messages` echoes it when Claude reads it, so a
//! `result` that arrives while a message is still unread does not make the worker look finished.

use super::worker::{cut, cut_middle, instructions, uuid, Core, Engine, Launch, Protocol, MAX_REPLY};
use super::manager::Wanted;
use super::roles::Files;
use super::{Ask, Permission, State, Tokens};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub use super::worker::Worker;

const TOOLS: &str = "Bash,Read,Edit,Write,Glob,Grep";
const READ_TOOLS: &str = "Bash,Read,Glob,Grep";

#[derive(Debug, Clone)]
pub struct Spec {
    pub bin: String,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub model: String,
    /// Load the folder's own CLAUDE.md and project settings.
    pub project_rules: bool,
    /// Even with bypass Claude asks about a few dangerous commands.
    pub permission: Permission,
    /// The text of its role; empty = none.
    pub role_text: String,
    pub files: Files,
    /// Muya's MCP server, when some of its tools are attached.
    pub muya: Option<Value>,
}

impl Spec {
    /// The signed-in user's own `claude` and login environment.
    pub fn for_user(w: &Wanted) -> Result<Self, String> {
        let bin = find_bin().ok_or(NO_CLAUDE)?;
        let env = own_session_env();
        let muya = if w.tools { Some(super::worker::muya_server()?) } else { None };
        let w = w.clone();
        Ok(Self { muya, bin, cwd: w.cwd, env, model: w.model, project_rules: w.project_rules, permission: w.permission, role_text: w.role_text, files: w.files })
    }
}

/// A worker is its own session, never a child of the one that asked for it.
pub(super) fn own_session_env() -> Vec<(String, String)> {
    crate::schedules::login_env()
        .iter()
        .filter(|(k, _)| *k != "CLAUDECODE" && !k.starts_with("CLAUDE_CODE_SESSION") && *k != "CLAUDE_CODE_ENTRYPOINT")
        .map(|(k, v)| (k.clone(), v.clone()))
        .chain([("MUYA_BACKGROUND".to_string(), "1".to_string())])
        .collect()
}

const NO_CLAUDE: &str = "Claude Code is missing or too old for background work. Install or update it.";

pub(super) fn find_bin() -> Option<String> {
    crate::agents::claude_bin_with_flags(&["--replay-user-messages", "--permission-prompts", "--strict-mcp-config", "--setting-sources"])
}

/// What the Agents page says about Claude: `{found, bin, signedIn, method, plan, error}`. Not found but with a `bin`: too old. Asks `claude auth status`, and passes on
/// nothing that identifies the account. `userSettings` and `host`: it is signed in only with the fields of §7.9.
pub fn connection() -> Value {
    status().0
}

/// The status and a number that differs between accounts, 0 when the status names none. The number is salted anew in
/// every daemon and is for memory only.
pub(super) fn connection_and_account(user_sign_in: bool) -> (Value, u64) {
    let (mut v, account) = status();
    if user_sign_in && v["userSettings"] == true {
        v["signedIn"] = true.into();
    }
    (v, account)
}

fn status() -> (Value, u64) {
    match find_bin() {
        Some(bin) => {
            let env: Vec<(String, String)> = crate::schedules::login_env().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            let (mut v, account) = status_of(&bin, env.clone(), Duration::from_secs(15));
            if v["signedIn"] == false {
                second_look(&bin, env, &mut v, Duration::from_secs(15));
            }
            v["bin"] = bin.into();
            (v, account)
        }
        None => (json!({"found": false, "bin": crate::agents::any_claude_bin(), "signedIn": false, "error": NO_CLAUDE}), 0),
    }
}

/// The same as a run finds it: with the switch on, a sign-in in the user's settings counts.
pub fn connection_with(user_sign_in: bool) -> Value {
    connection_and_account(user_sign_in).0
}

/// Where the settings files go; emptied at every start of `muyad`, so that a killed one leaves nothing behind for good.
static SETTINGS_DIR: OnceLock<PathBuf> = OnceLock::new();

pub(super) fn set_settings_dir(dir: PathBuf) {
    let _ = SETTINGS_DIR.set(dir);
}

fn second_look(bin: &str, env: Vec<(String, String)>, first: &mut Value, limit: Duration) {
    let Some(sign) = user_sign_in(&env) else { return };
    let file = sign.helper_file("status-");
    let mut lead = vec!["--setting-sources".to_string(), String::new()];
    if let Some(file) = &file {
        lead.extend(["--settings".into(), file.path().to_string_lossy().into_owned()]);
    }
    if look(bin, sign.over(env), lead, limit).0["signedIn"] != true {
        return;
    }
    first["userSettings"] = true.into();
    if let Some(host) = sign.host() {
        first["host"] = host.into();
    }
}

pub fn connection_of(bin: &str, env: Vec<(String, String)>, limit: Duration) -> Value {
    status_of(bin, env, limit).0
}

fn status_of(bin: &str, env: Vec<(String, String)>, limit: Duration) -> (Value, u64) {
    // A run loads no user settings, so the status must not either. Without such a file there is nothing to leave out.
    let lead = match settings_path(&env) {
        Some(file) if file.exists() => vec!["--setting-sources".to_string(), String::new()],
        _ => Vec::new(),
    };
    look(bin, env, lead, limit)
}

/// The fields of §7.9 that are passed on from `env` of the user's settings.
const SIGN_IN: [&str; 21] = [
    "ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_CUSTOM_HEADERS", "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL", "ANTHROPIC_DEFAULT_SONNET_MODEL", "ANTHROPIC_DEFAULT_HAIKU_MODEL", "CLAUDE_CODE_API_KEY_HELPER_TTL_MS",
    "CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX", "CLAUDE_CODE_SKIP_BEDROCK_AUTH", "CLAUDE_CODE_SKIP_VERTEX_AUTH",
    "AWS_BEARER_TOKEN_BEDROCK", "ANTHROPIC_BEDROCK_BASE_URL", "ANTHROPIC_VERTEX_BASE_URL", "ANTHROPIC_VERTEX_PROJECT_ID",
    "CLOUD_ML_REGION", "AWS_PROFILE", "AWS_REGION", "NODE_EXTRA_CA_CERTS",
];

/// What a run takes from the user's settings. No `Debug`: it can hold a token.
#[derive(Default)]
pub struct SignIn {
    helper: Option<String>,
    env: Vec<(String, String)>,
}

impl SignIn {
    /// The helper alone, in a file that is private (0600) and gone when dropped.
    pub(super) fn helper_file(&self, prefix: &str) -> Option<tempfile::NamedTempFile> {
        let helper = self.helper.as_ref()?;
        let dir = SETTINGS_DIR.get()?;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).ok()?;
        let mut file = tempfile::Builder::new().prefix(prefix).suffix(".json").tempfile_in(dir).ok()?;
        file.write_all(json!({ "apiKeyHelper": helper }).to_string().as_bytes()).ok()?;
        Some(file)
    }

    /// Only to tell one sign-in from another.
    pub(super) fn parts(&self) -> (&Option<String>, &[(String, String)]) {
        (&self.helper, &self.env)
    }

    pub(super) fn over(&self, mut env: Vec<(String, String)>) -> Vec<(String, String)> {
        env.retain(|(k, _)| !self.env.iter().any(|(name, _)| name == k));
        env.extend(self.env.iter().cloned());
        env
    }

    fn host(&self) -> Option<String> {
        let (_, address) = self.env.iter().find(|(k, _)| k == "ANTHROPIC_BASE_URL")?;
        gateway_http::Url::parse(address).ok()?.host_str().map(str::to_string)
    }
}

/// Where the user's Claude Code keeps its settings, as its environment says it.
fn settings_path(env: &[(String, String)]) -> Option<PathBuf> {
    let of = |name: &str| env.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty());
    let dir = of("CLAUDE_CONFIG_DIR").map(PathBuf::from).or_else(|| Some(Path::new(of("HOME")?).join(".claude")))?;
    Some(dir.join("settings.json"))
}

/// The sign-in fields of the user's own settings, never a project's. None = there are none.
pub fn user_sign_in(env: &[(String, String)]) -> Option<SignIn> {
    let file = std::fs::File::open(settings_path(env)?).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(1 << 20).read_to_string(&mut text).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    // The token of a Claude plan is never handed on (§1.5).
    let usable = |value: &str| !value.is_empty() && !value.contains('\0') && !value.contains("sk-ant-oat");
    let text_of = |value: &Value| match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    };
    let sign = SignIn {
        helper: v["apiKeyHelper"].as_str().filter(|h| usable(h)).map(str::to_string),
        env: SIGN_IN.iter().filter_map(|name| Some((name.to_string(), text_of(&v["env"][*name]).filter(|s| usable(s))?))).collect(),
    };
    (sign.helper.is_some() || !sign.env.is_empty()).then_some(sign)
}

/// The settings file of one run; removed when its process is gone.
struct SettingsFile(PathBuf);

impl SettingsFile {
    fn write(&self, settings: &Value) -> std::io::Result<()> {
        if let Some(dir) = self.0.parent() {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        // Written beside it and renamed, so that the name never holds a part of a file.
        let part = self.0.with_extension("part");
        let _ = std::fs::remove_file(&part);
        let written = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)
            .and_then(|mut file| file.write_all(settings.to_string().as_bytes()))
            .and_then(|()| std::fs::rename(&part, &self.0));
        if written.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        written
    }
}

impl Drop for SettingsFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A run with the switch "sign-in from my Claude Code settings" on.
pub struct SignedIn {
    spec: Spec,
    file: PathBuf,
    helper: Option<String>,
}

impl SignedIn {
    pub fn new(mut spec: Spec, file: PathBuf) -> Self {
        // The two are never combined: a project's settings could override the fields.
        spec.project_rules = false;
        let sign = user_sign_in(&spec.env).unwrap_or_default();
        spec.env = sign.over(std::mem::take(&mut spec.env));
        Self { spec, file, helper: sign.helper }
    }
}

impl Engine for SignedIn {
    fn launch(&self, session_id: &str, resume: bool) -> Launch {
        let mut launch = self.spec.launch(session_id, resume);
        let mut settings = json!({});
        // Exactly one `--settings`: the file takes the place of the argument, so no helper stands in the process list.
        if let Some(at) = launch.argv.iter().position(|a| a == "--settings") {
            let old: Vec<String> = launch.argv.drain(at..=at + 1).collect();
            settings = serde_json::from_str(&old[1]).unwrap_or_default();
        }
        if let Some(helper) = &self.helper {
            settings["apiKeyHelper"] = helper.clone().into();
        }
        let file = SettingsFile(self.file.clone());
        // A run never starts without its settings: the sandbox of a role that only reads is in them.
        if let Err(e) = file.write(&settings) {
            launch.refused = Some(format!("The settings file of this run could not be written ({e}), so it was not started."));
        }
        launch.argv.extend(["--settings".into(), self.file.to_string_lossy().into_owned()]);
        launch.keep = Some(Arc::new(file));
        launch
    }
}

fn look(bin: &str, env: Vec<(String, String)>, lead: Vec<String>, limit: Duration) -> (Value, u64) {
    let failed = |why: &str| (json!({"found": true, "signedIn": Value::Null, "error": why}), 0);
    let child = std::process::Command::new(bin)
        // No project's settings count for the sign-in.
        .current_dir("/")
        .args(lead)
        .args(["auth", "status"])
        .env_clear()
        .envs(env)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return failed("Claude Code could not be started.") };
    let (tx, rx) = channel();
    if let Some(out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = out.take(64 * 1024).read_to_string(&mut text);
            let _ = tx.send(text);
        });
    }
    let text = rx.recv_timeout(limit);
    let _ = child.kill();
    let _ = child.wait();
    let Ok(text) = text else { return failed("Claude Code did not answer in time.") };
    // Signed out also exits with 1, so only the answer counts.
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return failed("Claude Code gave no readable sign-in status.") };
    let Some(signed_in) = v["loggedIn"].as_bool() else { return failed("Claude Code gave no readable sign-in status.") };
    static SALT: OnceLock<std::hash::RandomState> = OnceLock::new();
    let who = ["email", "orgId"].map(|k| v[k].as_str().unwrap_or_default());
    let account = if who == ["", ""] { 0 } else { std::hash::BuildHasher::hash_one(SALT.get_or_init(Default::default), who) };
    (json!({"found": true, "signedIn": signed_in, "method": v["authMethod"], "plan": v["subscriptionType"], "error": Value::Null}), account)
}

/// The argv after the binary. The task is never here: it goes over stdin.
pub fn args(spec: &Spec, session_id: &str, resume: bool) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--replay-user-messages",
        "--permission-prompt-tool", "stdio", "--permission-mode", if spec.permission == Permission::Ask && spec.files != Files::Read { "default" } else { "bypassPermissions" },
        "--system-prompt", &instructions(&spec.role_text), "--tools", if spec.files == Files::Change { TOOLS } else { READ_TOOLS },
        "--strict-mcp-config", "--disable-slash-commands",
        "--setting-sources", if spec.project_rules { "project" } else { "" },
        if resume { "--resume" } else { "--session-id" }, session_id,
    ]
    .map(String::from)
    .to_vec();
    if !spec.model.trim().is_empty() {
        a.extend(["--model".into(), spec.model.trim().into()]);
    }
    if let Some(server) = &spec.muya {
        a.extend(["--mcp-config".into(), json!({"mcpServers": {"muya": server}}).to_string()]);
    }
    if spec.files == Files::Read {
        // Claude Code's own sandbox closes the folder. Without a sandbox it must not start.
        let real = std::fs::canonicalize(&spec.cwd).unwrap_or_else(|_| spec.cwd.clone().into());
        let sandbox = json!({"enabled": true, "failIfUnavailable": true, "autoAllowBashIfSandboxed": true, "allowUnsandboxedCommands": false,
            "filesystem": {"denyWrite": [spec.cwd, real]}});
        a.extend(["--settings".into(), json!({ "sandbox": sandbox }).to_string()]);
    }
    a
}

impl Engine for Spec {
    fn launch(&self, session_id: &str, resume: bool) -> Launch {
        let mut argv = vec![self.bin.clone()];
        argv.extend(args(self, session_id, resume));
        Launch {
            label: "Claude Code",
            argv,
            cwd: self.cwd.clone(),
            env: self.env.clone(),
            protocol: Box::new(StreamJson::default()),
            must_be_ready: None,
            on_spawn: None,
            keep: None,
            refused: None,
        }
    }
}

#[derive(Default)]
struct StreamJson {
    /// Muya ended the turn itself.
    stopped: bool,
    unread: HashSet<String>,
    /// Used by the turns that are over, and by the messages of the running one: a turn's own numbers come only at its end.
    past: Tokens,
    turn: HashMap<String, Tokens>,
    /// The running turn's model was refused.
    refused: bool,
}

fn tokens(u: &Value) -> Tokens {
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let cached = n("cache_read_input_tokens");
    Tokens { read: n("input_tokens") + n("cache_creation_input_tokens") + cached, cached, written: n("output_tokens") }
}

impl Protocol for StreamJson {
    fn on_line(&mut self, core: &mut Core, v: &Value) {
        match v["type"].as_str().unwrap_or_default() {
            "system" if v["subtype"] == "init" => {
                core.snap.key_source = v["apiKeySource"].as_str().unwrap_or_default().into();
            }
            "user" if v["isReplay"] == true => {
                if self.unread.remove(v["uuid"].as_str().unwrap_or_default()) {
                    core.snap.has_history = true;
                    core.snap.state = State::Working;
                }
            }
            "assistant" => {
                core.snap.state = State::Working;
                // Claude Code's own mark of a model it cannot use; its sentence is not matched.
                self.refused |= v["error"] == "model_not_found" && v["parent_tool_use_id"].is_null();
                // One message comes in several parts, each with the numbers of the whole message.
                if let Some(id) = v["message"]["id"].as_str() {
                    self.turn.insert(id.into(), tokens(&v["message"]["usage"]));
                    core.snap.tokens = self.turn.values().fold(self.past, |a, t| a + *t);
                }
            }
            "control_request" => {
                let (id, r) = (v["request_id"].as_str().unwrap_or_default(), &v["request"]);
                if r["subtype"] == "can_use_tool" {
                    core.snap.asks.push(Ask {
                        id: id.into(),
                        tool: r["tool_name"].as_str().unwrap_or_default().into(),
                        description: r["description"].as_str().unwrap_or_default().into(),
                        input: r["input"].clone(),
                    });
                } else {
                    let _ = core.write(&json!({"type": "control_response", "response": {
                        "subtype": "error", "request_id": id, "error": "Muya does not support this request."}}));
                }
            }
            "control_cancel_request" => core.snap.asks.retain(|a| v["request_id"] != a.id.as_str()),
            "result" => {
                let told = tokens(&v["usage"]);
                let seen = self.turn.drain().fold(Tokens::default(), |a, (_, t)| a + t);
                self.past = self.past + if told == Tokens::default() { seen } else { told };
                core.snap.tokens = self.past;
                core.snap.asks.clear();
                if let Some(text) = v["result"].as_str() {
                    core.snap.last_reply = cut_middle(text, MAX_REPLY);
                }
                let stopped = std::mem::take(&mut self.stopped);
                if std::mem::take(&mut self.refused) && v["is_error"] == true {
                    // It can do no work: the run ends as failed, never showing as finished first.
                    core.snap.refused_model = true;
                    let why = super::shown(&core.snap.last_reply, 300);
                    core.fail(&why);
                    core.snap.unread = self.unread.len();
                    return;
                }
                core.snap.error = match v["subtype"].as_str().unwrap_or_default() {
                    "success" => (v["is_error"] == true).then(|| core.snap.last_reply.clone()),
                    // The operator's Stop ends a turn the same way.
                    _ if stopped => None,
                    kind => Some(match v["errors"][0].as_str() {
                        Some(why) => cut(&format!("The turn broke off: {why}"), 500),
                        None => format!("The turn broke off ({}).", kind.replace('_', " ")),
                    }),
                };
                core.snap.state = if self.unread.is_empty() { State::Idle } else { State::Working };
            }
            _ => {}
        }
        core.snap.unread = self.unread.len();
    }

    fn send(&mut self, core: &mut Core, text: &str) -> Result<(), String> {
        let id = uuid();
        core.write(&json!({"type": "user", "uuid": id, "message": {"role": "user", "content": text}}))?;
        self.unread.insert(id);
        core.snap.unread = self.unread.len();
        Ok(())
    }

    fn stop(&mut self, core: &mut Core) -> Result<(), String> {
        self.stopped = true;
        core.write(&json!({"type": "control_request", "request_id": uuid(), "request": {"subtype": "interrupt"}}))
    }

    fn answer(&mut self, core: &mut Core, ask: &Ask, allow: bool) -> Result<(), String> {
        let r = if allow {
            json!({"behavior": "allow", "updatedInput": ask.input})
        } else {
            json!({"behavior": "deny", "message": "The operator refused this."})
        };
        core.write(&json!({"type": "control_response", "response": {"subtype": "success", "request_id": ask.id, "response": r}}))
    }
}
