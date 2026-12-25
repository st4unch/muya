//! The test of a model provider and the list of its models (docs/prd-agent-model-providers.md §7.4). It runs only when
//! the operator asks, one test at a time, through a one-time grant of the model proxy, and leaves nothing behind.

use super::manager::Wanted;
use super::model_proxy::{Ask, End, Failure, Grant, Reply};
use super::pi::{ModelAccess, Spec};
use super::pi_setup::{PiHome, VERSION};
use super::providers::{pi_entry, Patch, Provider, Providers, Trial};
use super::roles::Files;
use super::worker::{cut, Worker};
use super::{Permission, State};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use gateway_http::Url;
use zeroize::Zeroizing;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct CancelReq {
    pub test_id: String,
}

/// `test` and `models`: a saved provider by `id`, or a draft as the form holds it. No `Debug`: it holds the key.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct TestReq {
    pub id: Option<String>,
    pub provider: Option<Patch>,
    pub key: Option<Zeroizing<String>>,
    pub key_from: Option<String>,
    pub headers: BTreeMap<String, Zeroizing<String>>,
}

const NO_LIST: &str = "This server gives no model list. Type the model names.";
const NO_CALL: &str = "This model did not call a tool, so it cannot run agents.";
const NOT_STREAMED: &str = "The server does not stream.";
const OTHER_FORMAT: &str = "The answer is not in the chosen format. Check the type.";
const NO_FILE: &str = "The model did not write the file with a shell command.";
const INSTALL_PI: &str = "Install Pi to finish the test.";
const TOOL: &str = "report_ok";
/// The task of check 4. It passes when the file holds `ok` afterwards.
const TASK: &str = "Run exactly this shell command with your bash tool: printf ok > muya-test.txt\nThen answer with the single word done.";
const PROOF: &str = "muya-test.txt";

/// Why a test stopped without a result of its own.
enum Stop {
    Cancelled,
    Failed(String, Option<Value>),
}

fn failed(text: impl Into<String>) -> Stop {
    Stop::Failed(text.into(), None)
}

/// What passed, with the cached tokens and the suggestion of check 3.
#[derive(Default)]
struct Passed {
    text: String,
    cached: Option<u64>,
    suggested: Option<Value>,
}

pub struct Tester {
    providers: Arc<Providers>,
    /// Muya's Pi folder; only the installed program is used from it.
    pi: PathBuf,
    emit: Box<dyn Fn(Value) + Send + Sync>,
    running: Mutex<Option<(String, CancellationToken)>>,
    next: AtomicU64,
}

/// The one running test; dropping it frees the place.
struct Turn(Arc<Tester>);

impl Drop for Turn {
    fn drop(&mut self) {
        *self.0.lock() = None;
    }
}

impl Tester {
    pub fn new(providers: Arc<Providers>, pi: &Path, emit: impl Fn(Value) + Send + Sync + 'static) -> Arc<Self> {
        remove_left_folders();
        Arc::new(Self { providers, pi: pi.into(), emit: Box::new(emit), running: Mutex::new(None), next: AtomicU64::new(1) })
    }

    fn lock(&self) -> MutexGuard<'_, Option<(String, CancellationToken)>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `background.config.test`: refused here and now, or started; the results come as events.
    pub fn test(self: &Arc<Self>, req: TestReq) -> Result<Value, String> {
        let (id, cancel) = (format!("t-{}", self.next.fetch_add(1, Ordering::Relaxed)), CancellationToken::new());
        {
            let mut running = self.lock();
            if running.is_some() {
                return Err("LIMIT: A test is already running. Wait for it, or cancel it.".into());
            }
            *running = Some((id.clone(), cancel.clone()));
        }
        let turn = Turn(self.clone());
        let trial = self.providers.trial(req, true)?;
        let test_id = id.clone();
        std::thread::Builder::new().name("provider-test".into()).spawn(move || turn.0.clone().run(turn, &test_id, trial, &cancel)).map_err(|e| e.to_string())?;
        Ok(json!({ "testId": id }))
    }

    /// `background.config.testCancel`; a test that is over already is no error.
    pub fn cancel(&self, id: &str) {
        if let Some((_, cancel)) = self.lock().as_ref().filter(|(running, _)| running == id) {
            cancel.cancel();
        }
    }

    /// `background.config.models`: the model names the server lists.
    pub fn models(&self, req: TestReq) -> Result<Value, String> {
        let trial = self.providers.trial(req, false)?;
        let listed = list(&trial.grant, &trial.provider, &CancellationToken::new());
        self.providers.trial_over(&trial.provider.id);
        match listed {
            Ok(Some(models)) => Ok(json!({ "models": models })),
            Ok(None) => Err(format!("NOT_FOUND: {NO_LIST}")),
            Err(Stop::Failed(text, _)) => Err(format!("NOT_FOUND: {text}")),
            Err(Stop::Cancelled) => Err("NOT_FOUND: The request was cancelled.".into()),
        }
    }

    fn run(&self, turn: Turn, test_id: &str, trial: Trial, cancel: &CancellationToken) {
        let Trial { grant, provider, saved, hidden } = trial;
        let mut checks = Vec::new();
        let run_id = provider.id.clone();
        self.checks(test_id, grant, &provider, hidden, cancel, &mut checks);
        self.providers.trial_over(&run_id);
        if let Some((id, rev)) = saved.filter(|_| !cancel.is_cancelled()) {
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
            self.providers.record_test(&id, &rev, json!({"at": at, "checks": checks}));
        }
        // Free before the end is told, so that the next test can follow at once.
        drop(turn);
        (self.emit)(json!({"testId": test_id, "done": true}));
    }

    fn event(&self, test_id: &str, check: u8, outcome: &str, p: &Passed) {
        let mut event = json!({"testId": test_id, "check": check, "outcome": outcome, "text": p.text});
        if let Some(n) = p.cached {
            event["cachedTokens"] = json!(n);
        }
        if let Some(s) = &p.suggested {
            event["suggestedCompat"] = s.clone();
        }
        (self.emit)(event);
    }

    /// Runs the four checks, stopping at the first required one that fails.
    fn checks(&self, test_id: &str, grant: Grant, p: &Provider, hidden: Vec<String>, cancel: &CancellationToken, kept: &mut Vec<Value>) {
        let mut report = |check: u8, outcome: &str, passed: Passed| {
            self.event(test_id, check, outcome, &passed);
            let mut line = json!({"check": check, "outcome": outcome});
            if !passed.text.is_empty() {
                line["text"] = json!(passed.text);
            }
            kept.push(line);
        };
        let running = |check| self.event(test_id, check, "running", &Passed::default());
        let said = |text: &str| Passed { text: text.into(), ..Default::default() };
        running(1);
        match list(&grant, p, cancel) {
            Ok(Some(_)) => report(1, "passed", Passed::default()),
            Ok(None) => report(1, "skipped", said(NO_LIST)),
            Err(Stop::Failed(text, _)) => report(1, "failed", said(&text)),
            Err(Stop::Cancelled) => return report(1, "skipped", Passed::default()),
        }
        for (number, check) in [(2, answer as fn(&Grant, &Provider, &CancellationToken) -> Result<Passed, Stop>), (3, tool_call)] {
            running(number);
            match check(&grant, p, cancel) {
                Ok(passed) => report(number, "passed", passed),
                Err(Stop::Failed(text, suggested)) => return report(number, "failed", Passed { text, suggested, cached: None }),
                Err(Stop::Cancelled) => return report(number, "skipped", Passed::default()),
            }
        }
        let home = PiHome::new(&self.pi);
        if !home.installed() {
            return report(4, "skipped", said(INSTALL_PI));
        }
        running(4);
        match self.turn_of_pi(grant, p, hidden, cancel) {
            Ok(()) => report(4, "passed", Passed::default()),
            Err(Stop::Failed(text, _)) => report(4, "failed", said(&text)),
            Err(Stop::Cancelled) => report(4, "skipped", Passed::default()),
        }
    }

    /// Check 4: one real turn of Pi with a shell command, in a folder of its own that is gone afterwards.
    fn turn_of_pi(&self, grant: Grant, p: &Provider, mut hidden: Vec<String>, cancel: &CancellationToken) -> Result<(), Stop> {
        let broken = |e: std::io::Error| failed(format!("The test folder could not be made ({e})."));
        // Removed when this returns, on every path.
        let private = std::fs::Permissions::from_mode(0o700);
        let folder = tempfile::Builder::new().prefix("muya-test-").permissions(private).tempdir().map_err(broken)?;
        let root = std::fs::canonicalize(folder.path()).map_err(broken)?;
        let _in_use = lock_file(&root, true).map_err(broken)?;
        // Side by side: the sandbox of the agent closes Pi's folder.
        let (pi, work) = (root.join("pi"), root.join("work"));
        std::fs::create_dir(&pi).and_then(|()| std::fs::create_dir(&work)).map_err(broken)?;
        let app = format!("app-{VERSION}");
        std::os::unix::fs::symlink(self.pi.join(&app), pi.join(&app)).map_err(broken)?;
        let home = PiHome::new(&pi);
        home.write_models(|| Map::from_iter([(p.id.clone(), pi_entry(p))])).map_err(failed)?;
        let model = &p.models.first().ok_or_else(|| failed(NO_CALL))?.id;
        let limit = self.providers.proxy().check_time();
        let access = ModelAccess::new(grant, self.providers.proxy().socket(), &p.id, model, &p.api);
        let wanted = Wanted {
            engine: "pi".into(),
            cwd: work.to_string_lossy().into_owned(),
            model: format!("{}/{model}", p.id),
            permission: Permission::Auto,
            // No editing tools: the file can only come from the shell.
            files: Files::Check,
            access: Some(access.clone()),
            ..Default::default()
        };
        let result = (|| {
            hidden.extend(self.providers.hidden_env());
            let spec = Spec::for_user_without(home, &wanted, hidden).map_err(failed)?;
            let agent = Worker::start(&spec, None).map_err(failed)?;
            agent.send(TASK).map_err(failed)?;
            let result = watch(&agent, &work.join(PROOF), limit, cancel);
            agent.close();
            // The folder goes only after the process that writes into it.
            let end = Instant::now() + Duration::from_secs(5);
            while agent.snapshot().state != State::Closed && agent.snapshot().state != State::Failed && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            result
        })();
        access.grant.revoke();
        result
    }
}

/// Waits for the end of the one turn.
fn watch(agent: &Worker, proof: &Path, limit: Duration, cancel: &CancellationToken) -> Result<(), Stop> {
    let end = Instant::now() + limit;
    loop {
        if cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        let now = agent.snapshot();
        // Nobody is there to allow anything.
        for ask in &now.asks {
            let _ = agent.answer(&ask.id, false);
        }
        if matches!(now.state, State::Idle | State::Failed | State::Closed) {
            let written = proof_written(proof);
            if written && now.state == State::Idle {
                return Ok(());
            }
            let why = now.error.filter(|e| !e.is_empty()).unwrap_or_else(|| NO_FILE.into());
            return Err(failed(plain(&why, 300)));
        }
        if Instant::now() >= end {
            return Err(failed(timed_out()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The agent made this file, so it is taken for nothing but a short regular file: no link is followed, nothing blocks.
fn proof_written(path: &Path) -> bool {
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
    let Ok(file) = std::fs::OpenOptions::new().read(true).custom_flags(flags).open(path) else { return false };
    let mut head = Vec::new();
    file.metadata().is_ok_and(|m| m.is_file()) && file.take(16).read_to_end(&mut head).is_ok() && head.trim_ascii() == b"ok"
}

/// Held, by a lock that ends with this process, for as long as the folder of a test is in use.
const IN_USE: &str = "in-use";

fn lock_file(folder: &Path, create: bool) -> std::io::Result<std::fs::File> {
    // Locked by the open itself, so there is no moment between the file and its lock.
    let flags = libc::O_EXLOCK | libc::O_NONBLOCK | libc::O_NOFOLLOW;
    std::fs::OpenOptions::new().read(true).write(true).create_new(create).mode(0o600).custom_flags(flags).open(folder.join(IN_USE))
}

/// Folders that a killed `muyad` of this user left behind. One whose lock is held, or that has no lock file (made
/// this moment, or not by us), stays.
fn remove_left_folders() {
    let Ok(all) = std::fs::read_dir(std::env::temp_dir()) else { return };
    // SAFETY: plain getuid(2).
    let me = unsafe { libc::getuid() };
    for entry in all.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("muya-test-")) {
        let ours = entry.metadata().is_ok_and(|m| m.is_dir() && m.uid() == me);
        if !ours {
            continue;
        }
        if let Ok(_held) = lock_file(&entry.path(), false) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn timed_out() -> String {
    "No answer within 60 seconds.".into()
}

fn plain(text: &str, max: usize) -> String {
    let flat: String = text.chars().filter(|c| !unseen(*c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    cut(flat.trim(), max)
}

/// Characters that are not shown but change how a text reads: bidi marks and the other format characters.
fn unseen(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{890}'..='\u{891}' | '\u{8e2}' | '\u{180e}'
        | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}'
        | '\u{110bd}' | '\u{13430}'..='\u{1343f}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e007f}')
}

fn host_of(p: &Provider) -> String {
    Url::parse(&p.base_url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_else(|| "the server".into())
}

fn messages_api(p: &Provider) -> bool {
    p.api == "anthropic-messages"
}

fn headers(p: &Provider) -> &'static [(&'static str, &'static str)] {
    if messages_api(p) {
        &[("content-type", "application/json"), ("user-agent", "Muya"), ("anthropic-version", "2023-06-01")]
    } else {
        &[("content-type", "application/json"), ("user-agent", "Muya")]
    }
}

/// One request, and the sentence of §7.4 for everything that is not an answer to work with.
fn request(grant: &Grant, p: &Provider, ask: Ask, limit: Duration, cancel: &CancellationToken) -> Result<Reply, Stop> {
    let host = host_of(p);
    let reply = grant.probe(ask, limit, cancel).map_err(|f| match f {
        Failure::Unreachable { through: false } => failed(format!("Can't reach {host}. Check the address and VPN.")),
        Failure::Unreachable { through: true } => failed(format!("Can't reach {host} through your HTTP proxy.")),
        Failure::Tls => failed("The certificate is not trusted on this Mac."),
        Failure::PlainHttp => failed("This address is no longer inside your network. The key was not sent."),
        Failure::ProxyUnsupported => failed("Your shell sets a SOCKS proxy, which Muya cannot use. Set the network to direct."),
        Failure::Timeout => failed(timed_out()),
        Failure::Ended => failed(match grant.ended() {
            Some(End::Locked) => "The Password Store was locked, so the test stopped.",
            Some(End::SwitchedOff) => "The provider was switched off.",
            _ => "The provider changed, so the test stopped.",
        }),
        Failure::Cancelled => Stop::Cancelled,
    })?;
    let why = match reply.status {
        300..=399 => "The server redirects to another address. Enter the final address.",
        401 | 403 => return Err(failed(refused_sign_in(p, &reply.body))),
        429 => "The server says there were too many requests. Try again later.",
        _ if reply.kind.starts_with("text/html") => "This address answers with a web page, not with a model. Check the address.",
        404 => "No such path or model. Check `/v1` and the type.",
        _ => return Ok(reply),
    };
    Err(failed(why))
}

/// A wrong path can answer like a wrong key: some gateways do so for models on the bare `/v1`.
fn refused_sign_in(p: &Provider, body: &[u8]) -> String {
    let base = "The server refused the sign-in. The key is wrong, or the address is not the path for models.";
    let explained = serde_json::from_slice::<Value>(body).is_ok_and(|v| v["error"].is_object());
    let bare = Url::parse(&p.base_url).is_ok_and(|u| u.path().trim_end_matches('/') == "/v1");
    if explained && bare { format!("{base} Some gateways serve models under a longer path than /v1; look it up in the gateway's documentation.") } else { base.into() }
}

fn server_error(reply: &Reply) -> String {
    let said = plain(&String::from_utf8_lossy(&reply.body), 300);
    format!("The server answered with error {}. {said}", reply.status).trim_end().to_string()
}

/// Check 1: None = the server gives no list.
fn list(grant: &Grant, p: &Provider, cancel: &CancellationToken) -> Result<Option<Vec<Value>>, Stop> {
    let ask = Ask { path: if messages_api(p) { "/v1/models" } else { "/models" }, headers: headers(p), body: None, done: |_| false };
    let reply = match request(grant, p, ask, grant.check_time(), cancel) {
        // A server without a list is not at fault.
        Err(Stop::Failed(why, _)) if why.starts_with("No such path") => return Ok(None),
        reply => reply?,
    };
    if matches!(reply.status, 405 | 501) {
        return Ok(None);
    }
    if reply.status >= 400 {
        return Err(failed(server_error(&reply)));
    }
    let v: Value = serde_json::from_slice(&reply.body).unwrap_or_default();
    let usable = |id: &str| !id.is_empty() && id.len() <= 80 && !id.starts_with('-') && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:/[]@".contains(c));
    Ok(v["data"].as_array().map(|all| {
        all.iter()
            .filter_map(|m| {
                let id = m["id"].as_str().filter(|id| usable(id))?;
                let window = ["context_window", "context_length", "max_model_len", "max_input_tokens"].iter().find_map(|k| m[*k].as_u64().filter(|n| *n > 0));
                Some(match window {
                    Some(n) => json!({"id": id, "contextWindow": n}),
                    None => json!({ "id": id }),
                })
            })
            .take(500)
            .collect()
    }))
}

/// The setting that a 400 names and §7.5 can change, with the value to try.
fn suggestion(p: &Provider, compat: &Value, said: &str) -> Option<Value> {
    let names = |word: &str| {
        let part = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        said.match_indices(word).any(|(at, _)| !part(said[..at].chars().next_back()) && !part(said[at + word.len()..].chars().next()))
    };
    let change = |field: &str, value: Value| Some(json!({"field": field, "value": value}));
    let off = |word: &str, field: &str| (names(word) && compat[field] == true).then(|| json!({"field": field, "value": false}));
    match p.api.as_str() {
        "openai-completions" => {
            if names("max_tokens") || names("max_completion_tokens") {
                return match compat["maxTokensField"].as_str() {
                    Some("max_tokens") => change("maxTokensField", json!("max_completion_tokens")),
                    _ => change("maxTokensField", json!("max_tokens")),
                };
            }
            off("store", "supportsStore")
                .or_else(|| off("developer", "supportsDeveloperRole"))
                .or_else(|| off("stream_options", "supportsUsageInStreaming"))
                .or_else(|| off("strict", "supportsStrictMode"))
        }
        "openai-responses" => off("max_output_tokens", "supportsMaxOutputTokens").or_else(|| off("developer", "supportsDeveloperRole")),
        _ => off("cache_control", "supportsCacheControlOnTools"),
    }
}

/// A prefix that is long enough to be cached, the same in every request.
fn prefix() -> String {
    "This is a connection test of an OpenAI or Anthropic compatible server. Follow the last message exactly and briefly.\n".repeat(80)
}

/// The request of check 2, or with `tool` of check 3, as the settings of §7.5 shape it.
fn body(p: &Provider, model: &str, tool: bool) -> (&'static str, Vec<u8>) {
    let entry = pi_entry(p);
    let compat = &entry["compat"];
    let on = |name: &str| compat[name] == true;
    let system = if on("supportsDeveloperRole") { "developer" } else { "system" };
    let user = if tool { "Call the tool report_ok with the word ok." } else { "Reply with the single word ok." };
    let schema = json!({"type": "object", "properties": {"word": {"type": "string"}}, "required": ["word"]});
    let about = "Reports one word. It does nothing else.";
    let (path, mut body) = match p.api.as_str() {
        "openai-responses" => {
            let mut body = json!({"model": model, "stream": true, "store": false, "input": [{"role": system, "content": prefix()}, {"role": "user", "content": user}]});
            if on("supportsMaxOutputTokens") {
                body["max_output_tokens"] = json!(1024);
            }
            if tool {
                body["tools"] = json!([{"type": "function", "name": TOOL, "description": about, "parameters": schema}]);
                body["tool_choice"] = json!({"type": "function", "name": TOOL});
            }
            ("/responses", body)
        }
        "anthropic-messages" => {
            let mut body = json!({"model": model, "stream": true, "max_tokens": 1024, "messages": [{"role": "user", "content": user}],
                "system": [{"type": "text", "text": prefix(), "cache_control": {"type": "ephemeral"}}]});
            if tool {
                body["tools"] = json!([{"name": TOOL, "description": about, "input_schema": schema}]);
                body["tool_choice"] = json!({"type": "tool", "name": TOOL});
            }
            ("/v1/messages", body)
        }
        _ => {
            let content = match compat["cacheControlFormat"].as_str() {
                Some("anthropic") => json!([{"type": "text", "text": prefix(), "cache_control": {"type": "ephemeral"}}]),
                _ => json!(prefix()),
            };
            let mut body = json!({"model": model, "stream": true, "messages": [{"role": system, "content": content}, {"role": "user", "content": user}]});
            body[compat["maxTokensField"].as_str().unwrap_or("max_tokens")] = json!(1024);
            if on("supportsUsageInStreaming") {
                body["stream_options"] = json!({"include_usage": true});
            }
            if on("supportsStore") {
                body["store"] = json!(false);
            }
            if tool {
                let mut function = json!({"name": TOOL, "description": about, "parameters": schema});
                if on("supportsStrictMode") {
                    function["strict"] = json!(false);
                }
                body["tools"] = json!([{"type": "function", "function": function}]);
                body["tool_choice"] = json!({"type": "function", "function": {"name": TOOL}});
            }
            ("/chat/completions", body)
        }
    };
    body["model"] = json!(model);
    (path, body.to_string().into_bytes())
}

/// What a streamed answer held.
#[derive(Default)]
struct Seen {
    /// At least one event of the chosen format.
    known: bool,
    called: bool,
    arguments: bool,
    cached: Option<u64>,
}

fn read_stream(p: &Provider, body: &[u8]) -> Seen {
    let mut seen = Seen::default();
    for line in String::from_utf8_lossy(body).lines() {
        let Some(e) = line.strip_prefix("data:").and_then(|d| serde_json::from_str::<Value>(d.trim()).ok()) else { continue };
        let kind = e["type"].as_str().unwrap_or_default();
        let cached;
        match p.api.as_str() {
            "openai-responses" => {
                seen.known |= kind.starts_with("response.");
                seen.called |= kind == "response.output_item.added" && e["item"]["type"] == "function_call";
                seen.arguments |= kind == "response.function_call_arguments.delta";
                cached = &e["response"]["usage"]["input_tokens_details"]["cached_tokens"];
            }
            "anthropic-messages" => {
                seen.known |= matches!(kind, "message_start" | "content_block_start" | "content_block_delta" | "message_delta" | "message_stop");
                seen.called |= kind == "content_block_start" && e["content_block"]["type"] == "tool_use";
                seen.arguments |= e["delta"]["type"] == "input_json_delta";
                cached = &e["message"]["usage"]["cache_read_input_tokens"];
            }
            _ => {
                seen.known |= e["choices"].is_array();
                for call in e["choices"][0]["delta"]["tool_calls"].as_array().into_iter().flatten() {
                    seen.called |= call["function"]["name"].is_string();
                    seen.arguments |= call["function"]["arguments"].as_str().is_some_and(|a| !a.is_empty());
                }
                cached = &e["usage"]["prompt_tokens_details"]["cached_tokens"];
            }
        }
        seen.cached = cached.as_u64().or(seen.cached);
    }
    seen
}

/// The stream is over, though the server may keep the connection open.
fn finished(body: &[u8]) -> bool {
    let tail = &body[body.len().saturating_sub(4096)..];
    let has = |mark: &str| tail.windows(mark.len()).any(|w| w == mark.as_bytes());
    (has("data: [DONE]") || has("\"type\":\"message_stop\"") || has("event: response.completed")) && body.ends_with(b"\n\n")
}

/// One streamed request of check 2 or 3, within `limit`.
fn streamed(grant: &Grant, p: &Provider, tool: bool, limit: Duration, cancel: &CancellationToken) -> Result<Seen, Stop> {
    let model = &p.models.first().ok_or_else(|| failed("Add a model first."))?.id;
    let (path, sent) = body(p, model, tool);
    let reply = request(grant, p, Ask { path, headers: headers(p), body: Some(sent), done: finished }, limit, cancel)?;
    if reply.status >= 400 {
        let suggested = (reply.status == 400).then(|| suggestion(p, &pi_entry(p)["compat"], &String::from_utf8_lossy(&reply.body))).flatten();
        return Err(Stop::Failed(server_error(&reply), suggested));
    }
    let events = reply.kind.starts_with("text/event-stream") || reply.body.starts_with(b"data:") || reply.body.starts_with(b"event:");
    if !events {
        return Err(failed(if reply.kind.starts_with("application/json") { NOT_STREAMED } else { OTHER_FORMAT }));
    }
    let seen = read_stream(p, &reply.body);
    if !seen.known {
        return Err(failed(OTHER_FORMAT));
    }
    Ok(seen)
}

/// Check 2: a short streamed answer.
fn answer(grant: &Grant, p: &Provider, cancel: &CancellationToken) -> Result<Passed, Stop> {
    streamed(grant, p, false, grant.check_time(), cancel).map(|_| Passed::default())
}

/// Check 3: a forced tool call with streamed arguments, twice with the same prefix to see what is cached.
fn tool_call(grant: &Grant, p: &Provider, cancel: &CancellationToken) -> Result<Passed, Stop> {
    let end = Instant::now() + grant.check_time();
    let mut cached = None;
    for _ in 0..2 {
        let seen = streamed(grant, p, true, end.saturating_duration_since(Instant::now()), cancel)?;
        if !(seen.called && seen.arguments) {
            return Err(failed(NO_CALL));
        }
        cached = seen.cached;
    }
    let text = match cached {
        Some(n) => format!("{n} cached tokens"),
        None => "no caching reported".into(),
    };
    // Claude behind an OpenAI-format proxy caches only when asked to (§7.5).
    let claude = p.api == "openai-completions" && p.models.first().is_some_and(|m| m.id.contains("claude")) && !p.compat.contains_key("cacheControlFormat");
    let suggested = (claude && cached.unwrap_or(0) == 0).then(|| json!({"field": "cacheControlFormat", "value": "anthropic"}));
    Ok(Passed { text, cached, suggested })
}
