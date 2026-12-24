//! What the model provider tests share: the fake provider, the proxy and an RPC line to Pi or to its stand-in.
#![allow(dead_code)]

use muya_core::background::model_proxy::{Api, Auth, Grant, ModelProxy, Network, Seams, ShellProxy, Target};
use muya_core::background::pi_setup::MODEL_FETCH;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The three formats: its name in models.json, and what its base address ends with at the provider.
pub const FORMATS: [(Api, &str, &str); 3] = [(Api::Completions, "openai-completions", "/v1"), (Api::Responses, "openai-responses", "/v1"), (Api::Messages, "anthropic-messages", "")];
pub const MODEL: &str = "example-model";

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

/// Short enough for a socket address.
pub fn short_dir() -> tempfile::TempDir {
    tempfile::Builder::new().prefix("mm").tempdir_in("/tmp").unwrap()
}

pub fn wait_until(what: &str, within: Duration, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + within;
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub struct Provider {
    child: Child,
    pub port: u16,
    log: PathBuf,
}

impl Provider {
    /// `script`: the steps of `--script`; None = `--scripted`.
    pub fn start(dir: &Path, name: &str, script: Option<Value>) -> Self {
        let (port_file, log) = (dir.join(format!("{name}.port")), dir.join(format!("{name}.log")));
        let mut c = Command::new(env!("CARGO_BIN_EXE_model-provider-fixture"));
        c.arg("--port-file").arg(&port_file).arg("--log").arg(&log);
        match script {
            Some(steps) => {
                let file = dir.join(format!("{name}.json"));
                std::fs::write(&file, steps.to_string()).unwrap();
                c.arg("--script").arg(file);
            }
            None => {
                c.arg("--scripted");
            }
        }
        let child = c.spawn().unwrap();
        wait_until("the fake provider", Duration::from_secs(20), || port_file.exists());
        let port = std::fs::read_to_string(port_file).unwrap().parse().unwrap();
        Self { child, port, log }
    }

    pub fn log(&self) -> Vec<Value> {
        std::fs::read_to_string(&self.log).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    pub fn of(&self, kind: &str) -> Vec<Value> {
        self.log().into_iter().filter(|l| l["kind"] == kind).collect()
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct Proxy {
    pub proxy: Arc<ModelProxy>,
    _runtime: tokio::runtime::Runtime,
}

pub const KEY: &str = "SENTINEL-KEY-4711";

/// What a grant is given, for a provider on this Mac.
pub fn target(provider: &str, format: (Api, &str, &str), base_url: String) -> Target {
    Target {
        provider: provider.into(),
        name: "Example proxy".into(),
        api: format.0,
        base_url,
        auth: Auth::Bearer,
        key: Some(KEY.to_string().into()),
        headers: vec![],
        models: vec![MODEL.into()],
        network: Network::Auto,
        plain_http: false,
        shell_proxy: ShellProxy::default(),
    }
}

impl Proxy {
    pub fn new(state_dir: &Path) -> Self {
        Self::with(state_dir, Seams::default())
    }

    pub fn with(state_dir: &Path, seams: Seams) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let proxy = ModelProxy::with_seams(state_dir, runtime.handle().clone(), seams).unwrap();
        Self { proxy, _runtime: runtime }
    }

    pub fn of(&self, target: Target) -> Grant {
        self.proxy.grant(target, "run-1").unwrap()
    }

    pub fn grant(&self, provider: &str, format: (Api, &str, &str), port: u16) -> Grant {
        self.of(target(provider, format, format!("http://127.0.0.1:{port}{}", format.2)))
    }

    /// The extension, as `muyad` will write it for a run with a grant.
    pub fn extension(&self) -> PathBuf {
        let at = self.proxy.socket().with_file_name("model_fetch.js");
        std::fs::write(&at, MODEL_FETCH).unwrap();
        at
    }
}

/// The RPC lines of a Pi process, each with the time it was read.
pub struct Rpc {
    child: Child,
    to: Option<ChildStdin>,
    lines: Receiver<(u64, Value)>,
}

impl Rpc {
    pub fn start(argv: &[String], cwd: &Path, env: &[(String, String)]) -> Self {
        let mut child = Command::new(&argv[0])
            .args(&argv[1..])
            .current_dir(cwd)
            .env_clear()
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, lines) = channel();
        let out = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&l) {
                    if tx.send((now_ms(), v)).is_err() {
                        break;
                    }
                }
            }
        });
        let to = child.stdin.take();
        Self { child, to, lines }
    }

    pub fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    pub fn send(&mut self, line: Value) {
        writeln!(self.to.as_mut().unwrap(), "{line}").unwrap();
    }

    /// The next line that fits; what comes before it is dropped.
    pub fn wait(&mut self, what: &str, within: Duration, fits: impl Fn(&Value) -> bool) -> Result<(u64, Value), String> {
        let end = Instant::now() + within;
        loop {
            let left = end.checked_duration_since(Instant::now()).ok_or_else(|| format!("timed out: {what}"))?;
            let line = self.lines.recv_timeout(left).map_err(|e| format!("{what}: {e}"))?;
            if fits(&line.1) {
                return Ok(line);
            }
        }
    }

    pub fn ready(&mut self) {
        self.wait("the gate", Duration::from_secs(30), |v| v["type"] == "extension_ui_request" && v["statusText"] == "ready").unwrap();
    }

    pub fn say(&mut self, text: &str) {
        self.send(json!({"id": "p", "type": "prompt", "message": text, "streamingBehavior": "steer"}));
    }

    /// The turn to its end: when its first text arrived, and the last assistant message.
    pub fn turn(&mut self, within: Duration) -> Result<(Option<u64>, Value), String> {
        let (mut first, mut last) = (None, Value::Null);
        let end = Instant::now() + within;
        loop {
            let left = end.checked_duration_since(Instant::now()).ok_or_else(|| format!("the turn did not end; last answer {last}"))?;
            let (t, v) = self.wait("the turn", left, |_| true)?;
            match v["type"].as_str() {
                Some("message_update") if v["assistantMessageEvent"]["type"] == "text_delta" => first = first.or(Some(t)),
                Some("message_end") if v["message"]["role"] == "assistant" => last = v["message"].clone(),
                Some("agent_settled") => return Ok((first, last)),
                _ => {}
            }
        }
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        // A closed stdin ends both; the kill is for the one that does not listen.
        drop(self.to.take());
        let end = Instant::now() + Duration::from_secs(3);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn text(message: &Value) -> String {
    message["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect()
}
