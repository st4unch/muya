//! What the model provider tests share: the fake provider, the proxy and an RPC line to Pi or to its stand-in.
#![allow(dead_code)]

use muya_core::background::model_proxy::{Api, Auth, Grant, ModelProxy, Network, Seams, ShellProxy, Target};
use muya_core::background::pi_setup::{node_in, MODEL_FETCH};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The three formats: its name in models.json, and what its base address ends with at the provider.
pub const FORMATS: [(Api, &str, &str); 3] = [(Api::Completions, "openai-completions", "/v1"), (Api::Responses, "openai-responses", "/v1"), (Api::Messages, "anthropic-messages", "")];
pub const MODEL: &str = "example-model";
pub const PROVIDER: &str = "muya-example-000000000001";
pub const SOON: Duration = Duration::from_secs(20);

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
        Self::run(dir, name, script, None)
    }

    /// Scripted or not, over HTTPS with these certificates.
    pub fn tls(dir: &Path, name: &str, script: Option<Value>, certs: &Certs) -> Self {
        Self::run(dir, name, script, Some(certs))
    }

    fn run(dir: &Path, name: &str, script: Option<Value>, certs: Option<&Certs>) -> Self {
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
        if let Some(certs) = certs {
            c.arg("--tls-cert").arg(&certs.cert).arg("--tls-key").arg(&certs.key);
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

pub struct StandIn {
    pub pi: Rpc,
    pub folder: PathBuf,
}

/// A stand-in in a throwaway Pi folder, not yet bound to a grant.
pub fn stand_in(dir: &tempfile::TempDir, proxy: &Proxy, format: (Api, &str, &str)) -> StandIn {
    let node = node_in(std::env::split_paths(&std::env::var_os("PATH").unwrap())).expect("Node.js 22.19 or newer on the PATH");
    let root = dir.path().join(format!("pi-{}", format.1));
    let folder = root.join("app/node_modules/@earendil-works/pi-coding-agent/dist/bundle");
    let (agent, work) = (root.join("agent"), root.join("work"));
    for d in [&folder, &agent, &work] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(folder.join("cli.js"), include_str!("../fixtures/pi_standin.mjs")).unwrap();
    std::fs::write(folder.join("package.json"), r#"{"type":"module"}"#).unwrap();
    let models = json!({"providers": {PROVIDER: {"baseUrl": format!("https://muya.invalid/m/{PROVIDER}"), "api": format.1, "apiKey": "$MUYA_MODEL_RUN", "models": [{"id": MODEL}]}}});
    std::fs::write(agent.join("models.json"), models.to_string()).unwrap();
    let argv = [
        node,
        folder.join("cli.js").to_string_lossy().into_owned(),
        "--extension".into(),
        proxy.extension().to_string_lossy().into_owned(),
        "--model".into(),
        format!("{PROVIDER}/{MODEL}"),
    ];
    let env = [
        ("PATH", "/usr/bin:/bin".to_string()),
        ("HOME", root.to_string_lossy().into_owned()),
        ("PI_CODING_AGENT_DIR", agent.to_string_lossy().into_owned()),
        ("MUYA_MODEL_SOCKET", proxy.proxy.socket().to_string_lossy().into_owned()),
        ("MUYA_MODEL_RUN", "1".to_string()),
    ]
    .map(|(k, v)| (k.to_string(), v));
    let mut pi = Rpc::start(&argv, &work, &env);
    pi.ready();
    StandIn { pi, folder }
}

impl StandIn {
    pub fn bound(mut self, grant: &Grant) -> Self {
        grant.bind(self.pi.pid()).unwrap();
        self.pi.send(json!({"id": "s", "type": "get_state"}));
        let (_, v) = self.pi.wait("get_state", SOON, |v| v["command"] == "get_state").unwrap();
        assert_eq!(v["data"]["model"]["provider"], PROVIDER);
        self
    }

    pub fn ask(&mut self, task: &str) -> String {
        self.pi.say(task);
        text(&self.pi.turn(SOON).unwrap().1)
    }
}

/// A chat request as `RAW` and `CHILD` take it.
pub fn request(path: &str) -> Value {
    json!({"path": path, "headers": {"content-type": "application/json"}, "body": {"model": MODEL, "messages": [{"role": "user", "content": "hi"}]}})
}

/// Every name a test's provider can have, for the fake name service of §11.1.
pub fn dns_file(dir: &Path, names: Value) -> PathBuf {
    let at = dir.join("dns.json");
    std::fs::write(&at, names.to_string()).unwrap();
    at
}

pub struct Certs {
    pub ca: PathBuf,
    cert: PathBuf,
    key: PathBuf,
}

/// A throwaway authority and a server certificate from it for `names`, made now: no key is ever in the repository.
pub fn certs(dir: &Path, names: &[&str]) -> Certs {
    use rcgen::{BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose};
    let day = Duration::from_secs(86_400);
    let dated = |mut p: CertificateParams| {
        p.not_before = (SystemTime::now() - day).into();
        p.not_after = (SystemTime::now() + 300 * day).into();
        p
    };
    let mut ca = dated(CertificateParams::new(Vec::<String>::new()).unwrap());
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::DigitalSignature];
    ca.distinguished_name.push(DnType::CommonName, "Test authority");
    let ca_key = KeyPair::generate().unwrap();
    let ca_pem = ca.self_signed(&ca_key).unwrap().pem();
    let mut leaf = dated(CertificateParams::new(names.iter().map(|n| n.to_string()).collect::<Vec<_>>()).unwrap());
    leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    leaf.distinguished_name.push(DnType::CommonName, "Test server");
    let key = KeyPair::generate().unwrap();
    let cert = leaf.signed_by(&key, &Issuer::new(ca, ca_key)).unwrap();
    let out = Certs { ca: dir.join("ca.pem"), cert: dir.join("cert.pem"), key: dir.join("key.pem") };
    std::fs::write(&out.ca, ca_pem).unwrap();
    std::fs::write(&out.cert, cert.pem()).unwrap();
    std::fs::write(&out.key, key.serialize_pem()).unwrap();
    out
}

/// An HTTP proxy that only knows `CONNECT`, and leads every tunnel to `port` on this Mac.
pub fn connect_proxy(port: u16) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = seen.clone();
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            let into = into.clone();
            std::thread::spawn(move || {
                let mut head = Vec::new();
                let mut byte = [0u8];
                while !head.ends_with(b"\r\n\r\n") && client.read(&mut byte).is_ok_and(|n| n == 1) {
                    head.push(byte[0]);
                }
                into.lock().unwrap().push(String::from_utf8_lossy(&head).lines().next().unwrap_or_default().to_string());
                let Ok(mut server) = std::net::TcpStream::connect(("127.0.0.1", port)) else { return };
                let _ = client.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
                let (mut from_client, mut to_server) = (client.try_clone().unwrap(), server.try_clone().unwrap());
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from_client, &mut to_server);
                    let _ = to_server.shutdown(std::net::Shutdown::Write);
                });
                let _ = std::io::copy(&mut server, &mut client);
                let _ = client.shutdown(std::net::Shutdown::Write);
            });
        }
    });
    (url, seen)
}

/// The head and, unchunked, the body of one answer read from the model socket.
#[derive(Debug)]
pub struct Got {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The body reached its end; false when the connection was cut.
    pub whole: bool,
}

impl Got {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// None = the connection was closed without an answer.
pub fn parse(raw: &[u8]) -> Option<Got> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&raw[..end]).into_owned();
    let mut lines = head.lines();
    let status = lines.next()?.split(' ').nth(1)?.parse().ok()?;
    let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':')).map(|(n, v)| (n.to_ascii_lowercase(), v.trim().to_string())).collect();
    let mut got = Got { status, headers, body: Vec::new(), whole: false };
    let mut rest = &raw[end + 4..];
    if got.header("transfer-encoding") != Some("chunked") {
        got.whole = got.header("content-length").and_then(|v| v.parse::<usize>().ok()).is_none_or(|n| n == rest.len());
        got.body = rest.to_vec();
        return Some(got);
    }
    while let Some(at) = rest.windows(2).position(|w| w == b"\r\n") {
        let Ok(size) = usize::from_str_radix(&String::from_utf8_lossy(&rest[..at]), 16) else { break };
        if size == 0 {
            got.whole = true;
            break;
        }
        rest = &rest[at + 2..];
        got.body.extend_from_slice(&rest[..size.min(rest.len())]);
        rest = &rest[(size + 2).min(rest.len())..];
    }
    Some(got)
}

/// A request written straight to the socket by this process. `headers` are whole lines.
pub fn send(socket: &Path, method: &str, path: &str, headers: &[&str], body: &[u8]) -> std::os::unix::net::UnixStream {
    let mut to = std::os::unix::net::UnixStream::connect(socket).unwrap();
    // They fail on a connection that is already closed, which then reads as no answer.
    let _ = to.set_read_timeout(Some(Duration::from_secs(20)));
    let _ = to.set_write_timeout(Some(Duration::from_secs(20)));
    let mut head = format!("{method} {path} HTTP/1.1\r\nhost: muya.invalid\r\nconnection: close\r\ncontent-length: {}\r\n", body.len());
    for h in headers {
        head.push_str(h);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    let _ = to.write_all(head.as_bytes()).and_then(|()| to.write_all(body));
    to
}

pub fn read_all(mut from: std::os::unix::net::UnixStream) -> Option<Got> {
    let mut all = Vec::new();
    let _ = from.read_to_end(&mut all);
    parse(&all)
}

pub fn post(socket: &Path, path: &str, headers: &[&str], body: &[u8]) -> Option<Got> {
    read_all(send(socket, "POST", path, headers, body))
}
