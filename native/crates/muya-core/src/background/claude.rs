//! The Claude engine: the installed, unmodified `claude` in `-p` mode with stream-json both ways.
//! It signs in by itself; Muya never sees a credential.
//!
//! Every message carries a uuid and `--replay-user-messages` echoes it when Claude reads it, so a
//! `result` that arrives while a message is still unread does not make the worker look finished.

use super::worker::{cut, instructions, uuid, Core, Engine, Launch, Protocol, MAX_REPLY};
use super::manager::Wanted;
use super::roles::Files;
use super::{Ask, Permission, State, Tokens};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::mpsc::channel;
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
        // A worker is its own session, never a child of the one that asked for it.
        let env = crate::schedules::login_env()
            .iter()
            .filter(|(k, _)| *k != "CLAUDECODE" && !k.starts_with("CLAUDE_CODE_SESSION") && *k != "CLAUDE_CODE_ENTRYPOINT")
            .map(|(k, v)| (k.clone(), v.clone()))
            .chain([("MUYA_BACKGROUND".to_string(), "1".to_string())])
            .collect();
        let muya = if w.tools { Some(super::worker::muya_server()?) } else { None };
        let w = w.clone();
        Ok(Self { muya, bin, cwd: w.cwd, env, model: w.model, project_rules: w.project_rules, permission: w.permission, role_text: w.role_text, files: w.files })
    }
}

const NO_CLAUDE: &str = "Claude Code is missing or too old for background work. Install or update it.";

fn find_bin() -> Option<String> {
    crate::agents::claude_bin_with_flags(&["--replay-user-messages", "--permission-prompts", "--strict-mcp-config", "--setting-sources"])
}

/// What the Agents page says about Claude: `{found, bin, signedIn, method, plan, error}`. Not found but with a `bin`: too old. Asks `claude auth status`, and passes on
/// nothing that identifies the account.
pub fn connection() -> Value {
    match find_bin() {
        Some(bin) => {
            let mut v = connection_of(&bin, crate::schedules::login_env().iter().map(|(k, v)| (k.clone(), v.clone())).collect(), Duration::from_secs(15));
            v["bin"] = bin.into();
            v
        }
        None => json!({"found": false, "bin": crate::agents::any_claude_bin(), "signedIn": false, "error": NO_CLAUDE}),
    }
}

pub fn connection_of(bin: &str, env: Vec<(String, String)>, limit: Duration) -> Value {
    let failed = |why: &str| json!({"found": true, "signedIn": Value::Null, "error": why});
    let child = std::process::Command::new(bin)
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
    json!({"found": true, "signedIn": signed_in, "method": v["authMethod"], "plan": v["subscriptionType"], "error": Value::Null})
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
                    core.snap.last_reply = cut(text, MAX_REPLY);
                }
                let stopped = std::mem::take(&mut self.stopped);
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
