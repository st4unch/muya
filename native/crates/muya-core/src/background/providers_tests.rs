//! Records, keys and grants of custom providers (docs/prd-agent-model-providers.md §11.2). The vault and every file
//! are throwaway; the provider is a listener of this process on loopback; this process is the one a grant is bound to.

use super::*;
/// As the refusal says.
const CHANGE_EVERY_TEST: std::time::Duration = std::time::Duration::from_secs(10);
use crate::background::model_proxy::Seams;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const KEY: &str = "SENTINEL-KEY-4711";
const TEAM: &str = "SENTINEL-TEAM-0815";

/// A provider that records what it is asked. With `stream` it sends one event and then waits for the far side to close.
struct Fake {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
    connections: Arc<AtomicUsize>,
    closed: Arc<Mutex<Option<Instant>>>,
}

impl Fake {
    fn start(stream: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let fake = Self { port, requests: Arc::default(), connections: Arc::default(), closed: Arc::default() };
        let (requests, connections, closed) = (fake.requests.clone(), fake.connections.clone(), fake.closed.clone());
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                connections.fetch_add(1, Ordering::SeqCst);
                let (requests, closed) = (requests.clone(), closed.clone());
                std::thread::spawn(move || serve(s, stream, &requests, &closed));
            }
        });
        fake
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    fn asked(&self) -> String {
        self.requests.lock().unwrap().join("\n")
    }

    fn untouched(&self) -> bool {
        self.connections.load(Ordering::SeqCst) == 0
    }
}

fn serve(mut s: TcpStream, stream: bool, requests: &Mutex<Vec<String>>, closed: &Mutex<Option<Instant>>) {
    let mut got = Vec::new();
    let mut buf = [0u8; 4096];
    let complete = |got: &[u8]| {
        let text = String::from_utf8_lossy(got).into_owned();
        let Some((head, body)) = text.split_once("\r\n\r\n") else { return false };
        let length = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()));
        body.len() >= length.unwrap_or(0)
    };
    while !complete(&got) {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => got.extend_from_slice(&buf[..n]),
        }
    }
    requests.lock().unwrap().push(String::from_utf8_lossy(&got).into_owned());
    if stream {
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n7\r\ndata: 1\r\n");
        while matches!(s.read(&mut buf), Ok(n) if n > 0) {}
        *closed.lock().unwrap() = Some(Instant::now());
    } else {
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}");
    }
}

fn open(dir: &Path, vault: &Arc<CredStore>, runtime: &tokio::runtime::Runtime) -> Arc<Providers> {
    let seams = Seams { dns: Some(dir.join("dns.json")), ..Default::default() };
    Providers::open(Config {
        state_dir: dir.join("state"),
        audit_dir: dir.join("audit"),
        vault: vault.clone(),
        proxy: ModelProxy::with_seams(&dir.join("state"), runtime.handle().clone(), seams).unwrap(),
        shell: Box::new(ShellProxy::default),
        login: Box::new(Vec::new),
        claude: Box::new(|| json!({"signedIn": false})),
        changed: Box::new(|| {}),
    })
}

struct Fx {
    providers: Arc<Providers>,
    vault: Arc<CredStore>,
    runtime: tokio::runtime::Runtime,
    dir: tempfile::TempDir,
}

fn fx() -> Fx {
    // Short enough for a socket address.
    let dir = tempfile::Builder::new().prefix("mp").tempdir_in("/tmp").unwrap();
    std::fs::create_dir(dir.path().join("state")).unwrap();
    std::fs::write(dir.path().join("dns.json"), "{}").unwrap();
    let vault = Arc::new(credstore::test_store(dir.path()));
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let providers = open(dir.path(), &vault, &runtime);
    Fx { providers, vault, runtime, dir }
}

impl Fx {
    fn state(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    fn file(&self) -> PathBuf {
        self.state().join("agent-config.json")
    }

    /// The bytes of the record file and of the vault.
    fn disk(&self) -> (Vec<u8>, Vec<u8>) {
        (std::fs::read(self.file()).unwrap_or_default(), std::fs::read(self.dir.path().join("vault.enc")).unwrap())
    }

    fn lock(&self) {
        credstore::lock_store(&self.vault).unwrap();
    }

    fn unlock(&self) {
        self.runtime.block_on(credstore::credstore_unlock("pw".into(), &self.vault)).unwrap();
        self.providers.unlocked();
    }

    /// A new daemon: a locked vault and nothing in memory.
    fn restart(&mut self) {
        self.lock();
        let _ = std::fs::remove_file(self.state().join("model.sock"));
        self.providers = open(self.dir.path(), &self.vault, &self.runtime);
    }

    fn save(&self, request: Value) -> Result<Value, String> {
        self.providers.save(serde_json::from_value(request).unwrap()).map(|v| v["provider"].clone())
    }

    fn approve(&self, request: Value) -> Result<Value, String> {
        self.providers.approve(serde_json::from_value(request).unwrap()).map(|v| v["provider"].clone())
    }

    fn view(&self, id: &str) -> Value {
        self.providers.get(vec![])["providers"].as_array().unwrap().iter().find(|p| p["id"] == id).cloned().unwrap_or(Value::Null)
    }

    /// An edit with the `rev` of the version shown now.
    fn edit(&self, id: &str, mut request: Value) -> Result<Value, String> {
        request["id"] = json!(id);
        request["shown"] = self.view(id)["rev"].clone();
        self.save(request)
    }

    /// A provider with the key and one header, and its id.
    fn add(&self, url: &str, keep: bool) -> String {
        let v = self.save(json!({"provider": {"name": "Example proxy", "api": "openai-completions", "baseUrl": url, "auth": "bearer",
            "headerNames": ["x-team"], "models": [{"id": "example-model"}]}, "key": KEY, "headers": {"x-team": TEAM}, "keepWhileLocked": keep}));
        v.unwrap()["id"].as_str().unwrap().into()
    }

    fn grant(&self, id: &str) -> Result<Grant, Refusal> {
        let grant = self.providers.grant(id, "example-model", "run-1", "")?;
        grant.bind(std::process::id() as i32).unwrap();
        Ok(grant)
    }

    fn refused(&self, id: &str) -> Refusal {
        match self.grant(id) {
            Ok(_) => panic!("a grant was given"),
            Err(r) => r,
        }
    }

    fn call(&self, id: &str) -> UnixStream {
        let body = r#"{"model":"example-model"}"#;
        let mut s = UnixStream::connect(self.providers.proxy().socket()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(s, "POST /m/{id}/chat/completions HTTP/1.1\r\nhost: muya.invalid\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
        s
    }

    fn ask(&self, id: &str) -> String {
        let mut out = String::new();
        let _ = self.call(id).read_to_string(&mut out);
        out
    }

    /// A run in the middle of a stream.
    fn streaming(&self, id: &str) -> UnixStream {
        let mut s = self.call(id);
        let mut got = Vec::new();
        let mut buf = [0u8; 1024];
        while !String::from_utf8_lossy(&got).contains("data: 1") {
            let n = s.read(&mut buf).unwrap();
            assert!(n > 0, "{}", String::from_utf8_lossy(&got));
            got.extend_from_slice(&buf[..n]);
        }
        s
    }

    fn audit(&self) -> String {
        let Ok(files) = std::fs::read_dir(self.dir.path().join("audit")) else { return String::new() };
        files.flatten().map(|f| std::fs::read_to_string(f.path()).unwrap()).collect()
    }

    fn edit_on_disk(&self, change: impl Fn(&mut Value)) {
        let mut v: Value = serde_json::from_slice(&std::fs::read(self.file()).unwrap()).unwrap();
        change(&mut v["providers"][0]);
        std::fs::write(self.file(), v.to_string()).unwrap();
    }
}

fn closed_within_a_second(fake: &Fake, since: Instant) {
    while fake.closed.lock().unwrap().is_none() {
        assert!(since.elapsed() < Duration::from_secs(1), "the provider's connection stayed open");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn code(r: Result<Value, String>) -> String {
    let e = r.expect_err("it was accepted");
    e.split(':').next().unwrap().into()
}

#[test]
fn the_normal_form_of_an_address() {
    assert_eq!(normal_url("HTTPS://Models.Example.test:443/v1/?a=1").unwrap(), "https://models.example.test/v1?a=1");
    assert_eq!(normal_url("http://bücher.example.test:80/").unwrap(), "http://xn--bcher-kva.example.test");
    assert_eq!(normal_url("https://models.example.test:8443/v1//?b=2&a=1").unwrap(), "https://models.example.test:8443/v1?b=2&a=1");
    for bad in ["ftp://example.test", "https://user@example.test", "https://u:p@example.test", "https://example.test/#x", "models.example.test"] {
        assert!(normal_url(bad).is_err(), "{bad}");
    }
}

#[test]
fn ac1_the_key_is_in_the_vault_only_and_reaches_the_provider() {
    let (f, fake) = (fx(), Fake::start(false));
    let id = f.add(&fake.url(), false);
    assert_eq!(std::fs::metadata(f.file()).unwrap().permissions().mode() & 0o777, 0o600);
    let text = std::fs::read_to_string(f.file()).unwrap();
    assert!(!text.contains(KEY) && !text.contains(TEAM), "{text}");
    let answers = f.providers.get(vec![]).to_string();
    assert!(!answers.contains(KEY) && !answers.contains(TEAM) && !f.audit().contains("SENTINEL"), "{answers}");
    let _grant = f.grant(&id).unwrap();
    assert!(f.ask(&id).starts_with("HTTP/1.1 200"));
    let asked = fake.asked();
    assert!(asked.contains(&format!("authorization: Bearer {KEY}")) && asked.contains(&format!("x-team: {TEAM}")), "{asked}");
}

#[test]
fn ac3_the_credential_lists_neither_list_nor_resolve_a_provider_key() {
    let f = fx();
    let id = f.add("https://models.example.test/v1", false);
    assert!(credstore::list_meta(&f.vault).unwrap().is_empty());
    for reference in [id.as_str(), "Example proxy"] {
        assert!(credstore::secret_for_ref(&f.vault, reference).is_err());
        assert!(credstore::reveal_cred(&f.vault, reference).is_err());
    }
    assert!(credstore::secret_for_id(&f.vault, &id).unwrap().is_none(), "keyFrom cannot copy a provider's key either");
    // Another write of the vault keeps the map.
    credstore::add_credential(&f.vault, "other".into(), String::new(), "token".into(), "value".into()).unwrap();
    f.lock();
    f.unlock();
    assert_eq!(credstore::model_secret(&f.vault, &id).unwrap().unwrap().key.unwrap().as_str(), KEY);
}

#[test]
fn ac4_each_destination_field_changed_on_disk_refuses_the_start() {
    for field in ["api", "baseUrl", "auth", "headerNames", "network", "plainHttp"] {
        let (mut f, fake, other) = (fx(), Fake::start(false), Fake::start(false));
        let id = f.add(&fake.url(), false);
        f.edit_on_disk(|p| {
            p[field] = match field {
                "api" => json!("openai-responses"),
                "baseUrl" => json!(other.url()),
                "auth" => json!("x-api-key"),
                "headerNames" => json!(["x-other"]),
                "network" => json!("direct"),
                _ => json!(true),
            }
        });
        f.restart();
        f.unlock();
        let r = f.refused(&id);
        assert_eq!((r.state, r.text.as_str()), (Refused::ChangedOutside, "Example proxy was changed outside Muya. Review it under Agents › Configuration."), "{field}");
        assert_eq!(f.view(&id)["state"], "changed_outside", "{field}");
        assert!(other.untouched() && fake.untouched(), "{field}");
    }
}

#[test]
fn ac4_with_a_locked_vault_a_planted_keyless_record_gets_no_secret() {
    let (mut f, fake, other) = (fx(), Fake::start(false), Fake::start(false));
    let id = f.add(&fake.url(), true);
    f.edit_on_disk(|p| {
        p["baseUrl"] = json!(other.url());
        p["auth"] = json!("none");
    });
    f.restart();
    assert_eq!(f.refused(&id).state, Refused::Locked, "a header value is still needed");
    f.edit_on_disk(|p| p["headerNames"] = json!([]));
    f.restart();
    let _grant = f.grant(&id).unwrap();
    assert!(f.ask(&id).starts_with("HTTP/1.1 200"));
    let asked = other.asked();
    assert!(!asked.contains("SENTINEL") && !asked.to_ascii_lowercase().contains("authorization"), "{asked}");
}

#[test]
fn ac16_addresses_that_are_refused() {
    let f = fx();
    let save = |url: &str| f.save(json!({"provider": {"name": "P", "api": "openai-completions", "baseUrl": url, "auth": "none", "models": [{"id": "m"}]}}));
    for url in ["http://8.8.8.8/v1", "http://10.0.0.3/v1", "http://169.254.169.254/v1", "https://169.254.169.254/v1", "https://u:p@models.example.test/v1", "https://models.example.test/v1?api_key=abc", "https://models.example.test/v1?Access_Token=abc"] {
        assert_eq!(code(save(url)), "BAD_FIELD", "{url}");
    }
    assert!(!f.file().exists());
    assert!(save("http://127.0.0.1:9/v1").is_ok() && save("https://models.example.test/v1?api-version=2").is_ok());
}

#[test]
fn ac55_plain_http_by_name_and_the_place_in_the_network() {
    let f = fx();
    std::fs::write(f.dir.path().join("dns.json"), r#"{"inside.example.test":["10.0.0.5"],"out.example.test":["8.8.8.8"],"both.example.test":["10.0.0.5","8.8.8.8"]}"#).unwrap();
    let save = |host: &str, tick: bool| f.save(json!({"provider": {"name": "P", "api": "openai-completions", "baseUrl": format!("http://{host}/v1"), "auth": "none", "plainHttp": tick, "models": [{"id": "m"}]}}));
    assert_eq!(code(save("inside.example.test", false)), "BAD_FIELD");
    assert_eq!(code(save("out.example.test", true)), "BAD_FIELD");
    assert_eq!(code(save("both.example.test", true)), "BAD_FIELD");
    assert_eq!(code(save("gone.example.test", false)), "BAD_FIELD");
    for (host, place) in [("inside.example.test", "internal network"), ("gone.example.test", "unknown"), ("localhost:9", "this Mac")] {
        let id = save(host, true).unwrap()["id"].as_str().unwrap().to_string();
        assert_eq!(f.providers.place(&id).unwrap()["place"], place);
    }
}

#[test]
fn ac17_a_plan_token_is_refused_from_every_source() {
    let f = fx();
    let token = "sk-ant-oat01-dummy";
    let entry = credstore::add_credential(&f.vault, "plan".into(), String::new(), "token".into(), token.into()).unwrap();
    let provider = json!({"name": "P", "api": "anthropic-messages", "baseUrl": "https://models.example.test", "headerNames": ["x-team"], "models": [{"id": "m"}]});
    for request in [
        json!({"provider": provider, "key": token, "headers": {"x-team": "a"}}),
        json!({"provider": provider, "key": "fine", "headers": {"x-team": token}}),
        json!({"provider": provider, "keyFrom": entry.id, "headers": {"x-team": "a"}}),
    ] {
        assert_eq!(code(f.save(request)), "SUBSCRIPTION_TOKEN");
    }
    assert!(!f.file().exists() && f.providers.get(vec![])["providers"] == json!([]));
    f.lock();
    f.unlock();
    let guard = serde_json::to_string(&f.providers.get(vec![])).unwrap();
    assert!(!guard.contains("sk-ant"), "{guard}");
}

#[test]
fn ac19_ids() {
    let f = fx();
    let add = |name: &str| f.save(json!({"provider": {"name": name, "api": "openai-completions", "baseUrl": "https://models.example.test", "auth": "none", "models": [{"id": "m"}]}})).unwrap()["id"].as_str().unwrap().to_string();
    for name in ["Example proxy", "!touch pwned $HOME", "日本", "A very long name of a provider that goes on"] {
        assert!(id_form(&add(name)), "{name}");
    }
    let first = add("Again");
    f.providers.remove(&first, false).unwrap();
    assert_ne!(add("Again"), first);
}

#[test]
fn ac56_header_names_and_values_that_are_refused() {
    let f = fx();
    let save = |name: &str, value: &str| f.save(json!({"provider": {"name": "P", "api": "openai-completions", "baseUrl": "https://models.example.test", "auth": "none", "headerNames": [name], "models": [{"id": "m"}]}, "headers": {name: value}}));
    for name in ["authorization", "x-api-key", "host", "cookie", "connection", "transfer-encoding", "proxy-authorization", "x-forwarded-for", "X-Forwarded-Host"] {
        assert_eq!(code(save(name, "v")), "BAD_FIELD", "{name}");
    }
    for value in ["a\rb", "a\nb", "a\0b"] {
        assert_eq!(code(save("x-team", value)), "BAD_FIELD", "{value:?}");
    }
    assert!(!f.file().exists());
    assert!(save("x-team", "fine").is_ok());
}

#[test]
fn fields_and_limits_are_checked() {
    let f = fx();
    let base = json!({"name": "P", "api": "openai-completions", "baseUrl": "https://models.example.test", "auth": "none", "models": [{"id": "m"}]});
    let with = |field: &str, value: Value| {
        let mut p = base.clone();
        p[field] = value;
        f.save(json!({"provider": p}))
    };
    for (field, value) in [
        ("name", json!("")),
        ("name", json!("a\u{7}")),
        ("api", json!("other")),
        ("auth", json!("basic")),
        ("network", json!("vpn")),
        ("source", json!("elsewhere")),
        ("models", json!([])),
        ("models", json!([{"id": "a b"}])),
        ("models", json!([{"id": "-a"}])),
        ("models", json!([{"id": "a".repeat(81)}])),
        ("models", json!([{"id": "a"}, {"id": "a"}])),
        ("models", json!([{"id": "a", "contextWindow": 0}])),
        ("compat", json!({"supportsStore": "yes"})),
        ("compat", json!({"maxTokensField": "!rm"})),
        ("compat", json!({"supportsTemperature": true})),
        ("envNames", json!(["A B"])),
    ] {
        assert_eq!(code(with(field, value.clone())), "BAD_FIELD", "{field} {value}");
    }
    assert!(with("models", json!([{"id": "a b"}])).unwrap_err().contains("' '"), "the character is named");
    assert_eq!(code(with("models", json!((0..65).map(|i| json!({"id": format!("m{i}")})).collect::<Vec<_>>()))), "LIMIT");
    for _ in 0..MAX_PROVIDERS {
        f.save(json!({"provider": base})).unwrap();
    }
    assert_eq!(code(f.save(json!({"provider": base}))), "LIMIT");
}

#[test]
fn the_check_before_a_save_uses_a_stored_key_only_where_the_save_would_take_it() {
    let (mut f, fake) = (fx(), Fake::start(false));
    let url = fake.url();
    let id = f.add(&url, false);
    let ask = |f: &Fx, mut req: Value, saving: bool| {
        if req["shown"].is_null() {
            req["shown"] = f.view(req["id"].as_str().unwrap())["rev"].clone();
        }
        f.providers.trial(serde_json::from_value(req).unwrap(), true, saving).map(|_| Value::Null)
    };
    let other = Fake::start(false);
    assert_eq!(code(ask(&f, json!({"id": id, "provider": {"baseUrl": other.url()}}), true)), "KEY_REQUIRED", "another server");
    assert_eq!(code(ask(&f, json!({"id": id, "shown": "older", "key": "typed", "place": "this Mac", "provider": {"enabled": true}}), true)), "CHANGED", "not what was shown");
    let path = json!({"id": id, "provider": {"baseUrl": format!("{url}/deeper")}});
    assert!(ask(&f, path.clone(), true).is_ok());
    assert_eq!(code(ask(&f, path, false)), "KEY_REQUIRED", "a test alone does not");
    assert_eq!(code(ask(&f, json!({"id": id, "provider": {"headerNames": ["x-team", "x-more"]}}), true)), "KEY_REQUIRED", "a header without a value");
    // Changed on disk on the same server: an edit must not send the key there, an approval of what was shown may.
    f.edit_on_disk(|p| p["baseUrl"] = json!(format!("{url}/planted")));
    f.restart();
    f.unlock();
    let edit = json!({"id": id, "provider": {"baseUrl": format!("{url}/deeper")}});
    assert_eq!(code(ask(&f, edit, true)), "KEY_REQUIRED");
    assert!(ask(&f, json!({"id": id, "place": "this Mac", "provider": {"enabled": true}}), true).is_ok());
}

#[test]
fn ac69_a_stored_key_does_not_follow_to_another_scheme_host_or_port() {
    let (mut f, fake, other) = (fx(), Fake::start(false), Fake::start(false));
    let url = fake.url();
    for (what, to) in [
        ("scheme", url.replace("http://", "https://")),
        ("host", url.replace("127.0.0.1", "localhost")),
        ("port", other.url()),
    ] {
        let id = f.add(&url, false);
        let before = f.disk();
        let patch = json!({"baseUrl": to});
        for request in [
            json!({"provider": patch}),
            json!({"provider": patch, "key": "new"}),
            json!({"provider": patch, "headers": {"x-team": "new"}}),
        ] {
            let answer = f.edit(&id, request);
            assert!(answer.is_err(), "{what}: accepted without the key and every header value");
            assert_eq!(code(answer), "KEY_REQUIRED", "{what}");
        }
        assert_eq!(f.disk(), before, "{what}");
        assert!(f.edit(&id, json!({"provider": patch, "key": "new", "headers": {"x-team": "new"}})).is_ok(), "{what}");
        f.providers.remove(&id, false).unwrap();
    }
    assert!(fake.untouched() && other.untouched());

    // Changed on disk: an approval without the key does not take the planted address over.
    let id = f.add(&url, false);
    f.edit_on_disk(|p| p["baseUrl"] = json!(other.url()));
    f.restart();
    f.unlock();
    let shown = f.view(&id)["rev"].clone();
    let before = f.disk();
    assert_eq!(code(f.approve(json!({"id": id, "shown": shown, "place": "this Mac"}))), "KEY_REQUIRED");
    assert_eq!(f.disk(), before);
    assert!(other.untouched());
    assert_eq!(code(f.approve(json!({"id": id, "shown": shown, "place": "internet", "key": "new", "headers": {"x-team": "new"}}))), "CHANGED");
    f.approve(json!({"id": id, "shown": shown, "place": "this Mac", "key": "new", "headers": {"x-team": "new"}})).unwrap();
    let _grant = f.grant(&id).unwrap();
    f.ask(&id);
    assert!(other.asked().contains("Bearer new"));
}

#[test]
fn ac69_without_an_entry_there_is_no_key_to_protect() {
    let (f, fake) = (fx(), Fake::start(false));
    let v = f.save(json!({"provider": {"name": "Example proxy", "api": "openai-completions", "baseUrl": fake.url(), "models": [{"id": "example-model"}]}})).unwrap();
    assert_eq!(v["state"], "needs_key");
    let id = v["id"].as_str().unwrap();
    assert_eq!(f.edit(id, json!({"provider": {"name": "New name"}})).unwrap()["state"], "needs_key");
    let v = f.edit(id, json!({"provider": {"baseUrl": "https://models.example.test/v1"}})).unwrap();
    assert_eq!((v["state"].as_str(), v["id"].as_str()), (Some("needs_key"), Some(id)));
    let r = f.refused(id);
    assert_eq!((r.state, r.text.as_str()), (Refused::NeedsKey, "New name has no key. Enter it under Agents › Configuration."));
    assert!(fake.untouched());
}

#[test]
fn ac69_the_key_of_a_needs_key_provider_is_entered_through_the_review() {
    let (f, fake) = (fx(), Fake::start(false));
    let v = f.save(json!({"provider": {"name": "Example proxy", "api": "openai-completions", "baseUrl": fake.url(), "headerNames": ["x-team"], "models": [{"id": "example-model"}]}})).unwrap();
    let id = v["id"].as_str().unwrap();
    let before = f.disk();
    for request in [json!({"key": KEY}), json!({"headers": {"x-team": TEAM}}), json!({"key": KEY, "headers": {"x-team": TEAM}, "provider": {"name": "New name"}})] {
        let answer = f.edit(id, request.clone());
        assert_eq!(code(answer), "KEY_REQUIRED", "{request}");
    }
    assert_eq!(f.disk(), before);
    let shown = f.view(id)["rev"].clone();
    let v = f.approve(json!({"id": id, "shown": shown, "place": "this Mac", "key": KEY, "headers": {"x-team": TEAM}})).unwrap();
    assert_eq!(v["state"], "ready");
    // With its key stored, a save replaces it as before.
    assert!(f.edit(id, json!({"key": "new"})).is_ok());
}

#[test]
fn ac71_a_locked_vault_refuses_every_change_of_destination_and_key() {
    let (f, fake, other) = (fx(), Fake::start(false), Fake::start(false));
    let id = f.add(&fake.url(), false);
    f.lock();
    let before = f.disk();
    let patches = [
        json!({"baseUrl": other.url()}),
        json!({"baseUrl": format!("{}/other", fake.url())}),
        json!({"baseUrl": other.url(), "auth": "none", "headerNames": []}),
    ];
    for patch in &patches {
        assert_eq!(code(f.edit(&id, json!({"provider": patch}))), "VAULT_LOCKED", "{patch}");
        assert_eq!(code(f.edit(&id, json!({"provider": patch, "key": "new"}))), "VAULT_LOCKED", "{patch}");
    }
    for request in [json!({"key": "new"}), json!({"headers": {"x-team": "new"}}), json!({"keepWhileLocked": true})] {
        assert_eq!(code(f.edit(&id, request.clone())), "VAULT_LOCKED", "{request}");
    }
    assert_eq!(f.disk(), before);
    assert!(fake.untouched() && other.untouched());
    let v = f.edit(&id, json!({"provider": {"name": "Renamed"}})).unwrap();
    assert_eq!((v["state"].as_str(), v.get("keepWhileLocked")), (Some("locked"), None));
    assert_eq!(f.disk().1, before.1);
    f.unlock();
    let _grant = f.grant(&id).unwrap();
    f.ask(&id);
    assert!(fake.asked().contains(&format!("Bearer {KEY}")) && other.untouched());
}

#[test]
fn a_path_change_keeps_the_key_and_a_second_click_is_refused() {
    let (f, fake) = (fx(), Fake::start(false));
    let id = f.add(&fake.url(), false);
    let shown = f.view(&id)["rev"].clone();
    let request = json!({"id": id, "shown": shown, "provider": {"baseUrl": format!("{}/other", fake.url())}});
    f.save(request.clone()).unwrap();
    assert_eq!(code(f.save(request)), "CHANGED");
    let _grant = f.grant(&id).unwrap();
    f.ask(&id);
    assert!(fake.asked().contains("POST /v1/other/chat/completions") && fake.asked().contains(KEY));
}

#[test]
fn a_rename_does_not_take_over_a_destination_that_was_changed_outside() {
    let (mut f, fake) = (fx(), Fake::start(false));
    let id = f.add(&fake.url(), false);
    f.edit_on_disk(|p| p["baseUrl"] = json!(format!("{}/planted", fake.url())));
    f.restart();
    f.unlock();
    assert_eq!(f.edit(&id, json!({"provider": {"name": "New name"}})).unwrap()["state"], "changed_outside");
    for request in [json!({"keepWhileLocked": true}), json!({"provider": {"network": "direct"}}), json!({"key": "new"})] {
        assert_eq!(code(f.edit(&id, request.clone())), "CHANGED", "{request}");
    }
    assert_eq!(credstore::model_secret(&f.vault, &id).unwrap().unwrap().destination.base_url, fake.url());
}

#[test]
fn ac21_after_idle_lock_only_a_provider_that_stays_usable_starts() {
    let (f, fake) = (fx(), Fake::start(false));
    let (plain, kept) = (f.add(&fake.url(), false), f.add(&fake.url(), true));
    let running = f.grant(&plain).unwrap();
    f.lock();
    assert_eq!(f.providers.held_keys(), 1, "only with the option");
    let r = f.refused(&plain);
    assert_eq!((r.state, r.text.as_str()), (Refused::Locked, LOCKED_MSG));
    assert!(f.ask(&plain).starts_with("HTTP/1.1 200"), "a run from before the lock goes on");
    drop(running);
    let _grant = f.grant(&kept).unwrap();
    assert!(f.ask(&kept).starts_with("HTTP/1.1 200"));
    assert_eq!(fake.asked().matches(KEY).count(), 2);
}

#[test]
fn ac54_the_operators_lock_cuts_a_stream_and_a_restart_needs_one_unlock() {
    let (mut f, fake) = (fx(), Fake::start(true));
    let id = f.add(&fake.url(), true);
    let grant = f.grant(&id).unwrap();
    let mut s = f.streaming(&id);
    f.lock();
    let at = Instant::now();
    f.providers.operator_locked();
    closed_within_a_second(&fake, at);
    let mut rest = String::new();
    let _ = s.read_to_string(&mut rest);
    assert_eq!((f.providers.held_keys(), f.providers.proxy().status().grants), (0, 0));
    assert!(f.ask(&id).contains("The Password Store was locked, so this agent has no access to Example proxy."));
    assert_eq!(f.refused(&id).state, Refused::Locked);
    drop(grant);
    f.restart();
    assert_eq!(f.refused(&id).state, Refused::Locked);
    f.unlock();
    f.lock();
    assert!(f.grant(&id).is_ok(), "held from that unlock");
}

#[test]
fn ac64_end_access_ends_every_grant_and_forgets_every_held_key() {
    let (f, fake) = (fx(), Fake::start(true));
    let (plain, kept) = (f.add(&fake.url(), false), f.add(&fake.url(), true));
    let _grant = f.grant(&plain).unwrap();
    let _s = f.streaming(&plain);
    f.lock();
    assert_eq!((f.providers.held_keys(), f.providers.proxy().status().grants), (1, 1));
    let at = Instant::now();
    f.providers.end_access();
    closed_within_a_second(&fake, at);
    assert_eq!((f.providers.held_keys(), f.providers.proxy().status().grants), (0, 0));
    for id in [&plain, &kept] {
        assert_eq!(f.refused(id).state, Refused::Locked);
    }
}

#[test]
fn switching_off_and_editing_the_key_end_access_at_once() {
    let (f, fake) = (fx(), Fake::start(true));
    let id = f.add(&fake.url(), true);
    let _grant = f.grant(&id).unwrap();
    let _s = f.streaming(&id);
    f.lock();
    let at = Instant::now();
    f.providers.enable(&id, false).unwrap();
    closed_within_a_second(&fake, at);
    assert_eq!(f.providers.held_keys(), 0);
    assert!(f.ask(&id).contains("Example proxy was switched off."));
    let r = f.refused(&id);
    assert_eq!((r.state, r.text.as_str()), (Refused::Disabled, "Example proxy is switched off under Agents › Configuration."));
    f.unlock();
    f.providers.enable(&id, true).unwrap();
    assert_eq!(f.providers.held_keys(), 1);
    let _grant = f.grant(&id).unwrap();
    f.edit(&id, json!({"provider": {"name": "New name"}, "closeAgents": false})).unwrap();
    assert_eq!(f.providers.proxy().status().grants, 1, "a name leaves the run alone");
    f.edit(&id, json!({"key": "other"})).unwrap();
    assert_eq!(f.providers.proxy().status().grants, 0);
}

struct Agents(Mutex<Vec<String>>);

impl Runs for Agents {
    fn using(&self, _: &str) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
    fn close(&self, _: &str) {
        self.0.lock().unwrap().clear();
    }
}

#[test]
fn a_provider_in_use_is_changed_or_removed_only_with_close_agents() {
    let f = fx();
    let id = f.add("https://models.example.test/v1", false);
    let agents = Arc::new(Agents(Mutex::new(vec!["Sums".into(), "Words".into()])));
    f.providers.set_runs(agents.clone());
    assert_eq!(f.view(&id)["usedBy"], json!(["Sums", "Words"]));
    let before = f.disk();
    let e = f.edit(&id, json!({"key": "other"})).unwrap_err();
    assert!(e.starts_with("IN_USE: ") && e.contains("Sums, Words"), "{e}");
    assert!(f.providers.remove(&id, false).unwrap_err().starts_with("IN_USE"));
    assert_eq!(f.disk(), before);
    assert!(f.edit(&id, json!({"provider": {"name": "Named"}})).is_ok());
    f.edit(&id, json!({"key": "other", "closeAgents": true})).unwrap();
    assert!(agents.0.lock().unwrap().is_empty());
    *agents.0.lock().unwrap() = vec!["Sums".into()];
    f.providers.remove(&id, true).unwrap();
    assert!(agents.0.lock().unwrap().is_empty() && f.view(&id).is_null());
    assert!(credstore::model_secret(&f.vault, &id).unwrap().is_none());
}

#[test]
fn removing_needs_the_vault_for_a_key_and_the_default_stays_as_missing() {
    let f = fx();
    let id = f.add("https://models.example.test/v1", false);
    let model = format!("{id}/example-model");
    assert!(f.providers.set_default("muya-x-000000000000/m").is_err());
    f.providers.set_default(&model).unwrap();
    assert_eq!(f.providers.get(vec![])["defaultState"], "ok");
    f.lock();
    let before = f.disk();
    assert!(f.providers.remove(&id, false).unwrap_err().starts_with("VAULT_LOCKED"));
    assert_eq!(f.disk(), before);
    f.unlock();
    f.providers.remove(&id, false).unwrap();
    let v = f.providers.get(vec![]);
    assert_eq!((v["defaultState"].as_str(), v["piDefaultModel"].as_str()), (Some("missing"), Some(model.as_str())));
    let r = f.providers.resolve(&id, "example-model").err().unwrap();
    assert_eq!((r.state, r.text.as_str()), (Refused::Missing, "The model example-model no longer exists. Choose another one."));
}

#[test]
fn a_failed_file_write_takes_the_vault_entry_back() {
    let f = fx();
    let id = f.add("https://models.example.test/v1", false);
    std::fs::set_permissions(f.state(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let failed = f.edit(&id, json!({"key": "other"}));
    let removed = f.providers.remove(&id, false);
    std::fs::set_permissions(f.state(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(failed.unwrap_err().starts_with("The settings could not be saved"));
    assert!(removed.is_err());
    assert_eq!(credstore::model_secret(&f.vault, &id).unwrap().unwrap().key.unwrap().as_str(), KEY);
    assert!(f.view(&id)["state"] == "ready");
}

/// Another copy of Muya has the same vault open and saves a new key; this manager still has the old one in memory.
#[test]
fn a_save_does_not_write_back_a_key_that_another_copy_replaced() {
    let theirs = |f: &Fx, id: &str| {
        let other = credstore::test_second_holder(f.dir.path());
        let mut entry = credstore::model_secret(&other, id).unwrap().unwrap();
        entry.key = Some(Zeroizing::new("theirs".into()));
        entry.other.insert("newer".into(), json!(1.5));
        credstore::model_secret_set(&other, id, Some(entry)).unwrap();
        let _ = credstore::add_credential(&other, "their entry".into(), String::new(), "token".into(), "v".into());
    };
    let on_disk = |f: &Fx, id: &str| credstore::model_secret(&credstore::test_second_holder(f.dir.path()), id).unwrap();
    let key = |e: &Option<ModelSecret>| e.as_ref().unwrap().key.as_ref().unwrap().to_string();

    // An edit that is about something else keeps their key and what a newer Muya wrote.
    let f = fx();
    let id = f.add("https://models.example.test/v1", false);
    theirs(&f, &id);
    f.edit(&id, json!({"headers": {"x-team": "mine"}})).unwrap();
    let entry = on_disk(&f, &id);
    assert_eq!((key(&entry).as_str(), entry.as_ref().unwrap().headers["x-team"].as_str()), ("theirs", "mine"));
    assert_eq!(entry.unwrap().other["newer"], json!(1.5));
    assert_eq!(credstore::list_meta(&credstore::test_second_holder(f.dir.path())).unwrap().len(), 1);

    // An edit that is taken back leaves the entry that was there, not the one this manager knew.
    theirs(&f, &id);
    std::fs::set_permissions(f.state(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let failed = f.edit(&id, json!({"headers": {"x-team": "other"}}));
    let removed = f.providers.remove(&id, false);
    std::fs::set_permissions(f.state(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(failed.is_err() && removed.is_err());
    let entry = on_disk(&f, &id);
    assert_eq!((key(&entry).as_str(), entry.as_ref().unwrap().headers["x-team"].as_str()), ("theirs", "mine"));

    // Another provider: theirs stays as it is.
    let second = f.add("https://second.example.test/v1", false);
    assert_eq!((key(&on_disk(&f, &id)).as_str(), key(&on_disk(&f, &second)).as_str()), ("theirs", KEY));
    f.providers.remove(&id, false).unwrap();
    assert!(on_disk(&f, &id).is_none() && on_disk(&f, &second).is_some());
}

/// Another copy moves the provider while this save waits for the vault, so the second look refuses what the first one allowed.
#[test]
fn a_refused_save_ends_no_agents_access() {
    let (f, fake) = (fx(), Fake::start(true));
    let id = f.add(&fake.url(), false);
    let _grant = f.grant(&id).unwrap();
    let grants = || f.providers.proxy().status().grants;
    let hooks = f.dir.path().join("MUYA_TEST_VAULT");
    std::fs::create_dir(&hooks).unwrap();
    std::fs::write(hooks.join("pause-P2"), "").unwrap();
    let (folder, theirs) = (f.dir.path().to_owned(), id.clone());
    let other = std::thread::spawn(move || {
        credstore::test_use_folder(&folder);
        let store = credstore::test_second_holder(&folder);
        let mut entry = credstore::model_secret(&store, &theirs).unwrap().unwrap();
        entry.destination.base_url = "https://moved.example.test/v1".into();
        credstore::model_secret_set(&store, &theirs, Some(entry)).unwrap();
    });
    while !hooks.join("reached-P2").exists() {
        std::thread::sleep(Duration::from_millis(5));
    }
    // After the look before the checks has given up (2 s), and before the write does (4 s).
    let release = std::thread::spawn({ let pause = hooks.join("pause-P2"); move || { std::thread::sleep(Duration::from_secs(3)); std::fs::remove_file(pause).unwrap() } });
    assert_eq!(code(f.edit(&id, json!({"key": "other"}))), "KEY_REQUIRED");
    release.join().unwrap();
    other.join().unwrap();
    assert_eq!(grants(), 1);

    // Neither do a vault or a settings file that cannot be written, also for a removal.
    let (f, fake) = (fx(), Fake::start(true));
    let id = f.add(&fake.url(), false);
    let _grant = f.grant(&id).unwrap();
    let grants = || f.providers.proxy().status().grants;
    let hooks = f.dir.path().join("MUYA_TEST_VAULT");
    std::fs::create_dir(&hooks).unwrap();
    std::fs::write(hooks.join("fail-rename"), "").unwrap();
    assert!(f.edit(&id, json!({"key": "other"})).is_err() && f.providers.remove(&id, false).is_err());
    std::fs::remove_file(hooks.join("fail-rename")).unwrap();
    std::fs::set_permissions(f.state(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let refused = [f.edit(&id, json!({"key": "other"})).is_err(), f.edit(&id, json!({"provider": {"enabled": false}})).is_err(), f.providers.remove(&id, false).is_err()];
    std::fs::set_permissions(f.state(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!((refused, grants()), ([true; 3], 1));
    f.edit(&id, json!({"key": "other"})).unwrap();
    assert_eq!(grants(), 0);
}

/// What was checked and what is written are two looks at the vault: the second decides, and an undo spares a later entry.
#[test]
fn a_provider_entry_is_planned_from_what_the_vault_has_at_that_moment() {
    let f = fx();
    let id = f.add("https://models.example.test/v1", false);
    let set = |key: &str| {
        let other = credstore::test_second_holder(f.dir.path());
        let mut entry = credstore::model_secret(&other, &id).unwrap().unwrap();
        entry.key = Some(Zeroizing::new(key.into()));
        credstore::model_secret_set(&other, &id, Some(entry)).unwrap();
    };
    set("second");
    let edit = credstore::model_secret_edit(&f.vault, &id, |entry| {
        let mut entry = entry.cloned().unwrap();
        assert_eq!(entry.key.as_ref().unwrap().as_str(), "second");
        entry.keep_while_locked = true;
        Ok(Some(Some(entry)))
    });
    let edit = edit.unwrap().unwrap().unwrap();
    set("third");
    credstore::model_secret_undo(&f.vault, &id, edit).unwrap();
    assert_eq!(credstore::model_secret(&f.vault, &id).unwrap().unwrap().key.unwrap().as_str(), "third");
}

#[test]
fn an_unreadable_file_is_set_aside_and_the_default_stays_lost() {
    let mut f = fx();
    std::fs::write(f.file(), "{nonsense").unwrap();
    f.restart();
    assert_eq!(std::fs::read_to_string(f.state().join("agent-config.json.unreadable")).unwrap(), "{nonsense");
    f.restart();
    let v = f.providers.get(vec![]);
    assert_eq!((v["defaultState"].as_str(), v["providers"].clone(), v["readOnly"].clone()), (Some("lost"), json!([]), Value::Null));
    f.providers.set_default("").unwrap();
    f.restart();
    assert_eq!(f.providers.get(vec![])["defaultState"], "ok");
}

#[test]
fn a_file_of_a_newer_muya_is_left_alone() {
    let mut f = fx();
    let text = r#"{"schema":2,"providers":[{"new":"shape"}]}"#;
    std::fs::write(f.file(), text).unwrap();
    f.restart();
    let v = f.providers.get(vec![]);
    assert_eq!((v["defaultState"].as_str(), v["readOnly"].as_str()), (Some("lost"), Some(NEWER)));
    assert!(f.providers.set_default("").unwrap_err().starts_with("NEWER_FILE"));
    assert_eq!(code(f.save(json!({"provider": {"name": "P"}}))), "NEWER_FILE");
    assert_eq!(std::fs::read_to_string(f.file()).unwrap(), text);
}

#[test]
fn a_proposal_waits_is_refused_and_goes_after_seven_days() {
    let mut f = fx();
    let pending = |id: &str, at: u64| {
        json!({"id": id, "name": "Example proxy", "approval": "pending", "enabled": true, "api": "openai-completions", "baseUrl": "https://models.example.test/v1",
            "auth": "bearer", "network": "auto", "models": [{"id": "example-model", "name": "m", "contextWindow": 1, "maxTokens": 1, "reasoning": false, "images": false}],
            "source": "agent", "proposedBy": {"session": "docs tab", "at": at}, "createdAt": at, "changedAt": at})
    };
    let (new, old) = ("muya-new-000000000001", "muya-old-000000000002");
    std::fs::write(f.file(), json!({"schema": 1, "providers": [pending(new, now_ms()), pending(old, now_ms() - PROPOSAL_MS - 1000)]}).to_string()).unwrap();
    f.restart();
    f.unlock();
    assert!(f.view(old).is_null());
    assert_eq!(f.view(new)["state"], "pending");
    let r = f.refused(new);
    assert_eq!((r.state, r.text.as_str()), (Refused::Pending, format!("{new} waits for your approval under Agents › Configuration.").as_str()));
    assert_eq!(code(f.edit(new, json!({"key": "k"}))), "CHANGED");
    assert!(f.providers.reject("muya-none-000000000000").unwrap_err().starts_with("NOT_FOUND"));
    f.providers.reject(new).unwrap();
    assert!(f.view(new).is_null());
    assert!(f.audit().contains("model_provider.reject") && f.audit().contains("docs tab"));
}

#[test]
fn without_a_password_store_only_a_provider_without_a_key_can_be_saved() {
    let (f, fake) = (fx(), Fake::start(false));
    f.lock();
    std::fs::remove_file(f.dir.path().join("vault.enc")).unwrap();
    let save = |auth: &str| f.save(json!({"provider": {"name": "Local", "api": "openai-completions", "baseUrl": fake.url(), "auth": auth, "models": [{"id": "example-model"}]}}));
    assert_eq!(code(save("bearer")), "VAULT_MISSING");
    let v = save("none").unwrap();
    assert_eq!((v["state"].as_str(), f.providers.get(vec![])["vault"].as_str()), (Some("ready"), Some("missing")));
    let id = v["id"].as_str().unwrap();
    let _grant = f.grant(id).unwrap();
    assert!(f.ask(id).starts_with("HTTP/1.1 200"));
}

#[test]
fn a_key_that_cannot_be_sent_is_refused_at_save() {
    let f = fx();
    let provider = json!({"name": "P", "api": "openai-completions", "baseUrl": "https://models.example.test", "models": [{"id": "m"}]});
    for key in ["a\u{7}b", "a\u{7f}b", "a\nb", ""] {
        assert_eq!(code(f.save(json!({"provider": provider, "key": key}))), "BAD_FIELD", "{key:?}");
    }
    assert!(!f.file().exists());
}

#[test]
fn an_edit_that_switches_off_ends_access_like_the_switch() {
    let (f, fake) = (fx(), Fake::start(true));
    let id = f.add(&fake.url(), true);
    let _grant = f.grant(&id).unwrap();
    let _s = f.streaming(&id);
    let at = Instant::now();
    f.edit(&id, json!({"provider": {"enabled": false}})).unwrap();
    closed_within_a_second(&fake, at);
    assert_eq!(f.providers.held_keys(), 0);
    assert!(f.ask(&id).contains("Example proxy was switched off."));
}

#[test]
fn key_from_takes_an_entry_by_its_id_only() {
    let f = fx();
    let entry = credstore::add_credential(&f.vault, "proxy key".into(), String::new(), "token".into(), KEY.into()).unwrap();
    let provider = json!({"name": "P", "api": "openai-completions", "baseUrl": "https://models.example.test", "models": [{"id": "m"}]});
    assert_eq!(code(f.save(json!({"provider": provider, "keyFrom": "proxy key"}))), "NOT_FOUND");
    assert_eq!(code(f.save(json!({"provider": provider, "keyFrom": entry.id, "key": "k"}))), "BAD_FIELD");
    f.lock();
    assert_eq!(code(f.save(json!({"provider": provider, "keyFrom": entry.id}))), "VAULT_LOCKED");
    assert!(!f.file().exists());
}

#[test]
fn a_socket_another_daemon_holds_is_named_as_such() {
    let f = fx();
    let id = f.add("https://models.example.test/v1", false);
    let _other = std::os::unix::net::UnixListener::bind(f.state().join("model.sock")).unwrap();
    let r = f.refused(&id);
    assert_eq!((r.state, r.text.as_str()), (Refused::Unavailable, "Muya could not open its model connection."));
}

#[test]
fn a_grant_that_ends_keeps_no_key_header_value_or_client() {
    type Ending = fn(&Fx, &str);
    let endings: [(&str, Ending); 5] = [
        ("the operator's Lock", |f, _| {
            f.lock();
            f.providers.operator_locked();
        }),
        ("end access", |f, _| f.providers.end_access()),
        ("switch off", |f, id| f.providers.enable(id, false).unwrap()),
        ("edit", |f, id| drop(f.edit(id, json!({"key": "another-key-value"})).unwrap())),
        ("removal", |f, id| f.providers.remove(id, false).unwrap()),
    ];
    for (what, end) in endings {
        let (f, fake) = (fx(), Fake::start(false));
        let id = f.add(&fake.url(), false);
        let grant = f.grant(&id).unwrap();
        f.ask(&id);
        assert_eq!(grant.memory(), (true, 1, true), "{what}: before");
        end(&f, &id);
        assert_eq!(grant.memory(), (false, 0, false), "{what}");
    }
}

#[test]
fn muyas_and_pis_own_variables_are_never_named_or_removed() {
    let mut f = fx();
    let login = |dir: &Path, vault: &Arc<CredStore>, runtime: &tokio::runtime::Runtime| {
        Providers::open(Config {
            state_dir: dir.join("state"),
            audit_dir: dir.join("audit"),
            vault: vault.clone(),
            proxy: ModelProxy::with_seams(&dir.join("state"), runtime.handle().clone(), Seams::default()).unwrap(),
            shell: Box::new(ShellProxy::default),
            login: Box::new(|| ["PI_CODING_AGENT_DIR", "MUYA_BACKGROUND", "OTHER_NAME"].map(|n| (n.to_string(), KEY.to_string())).to_vec()),
            claude: Box::new(|| json!({"signedIn": false})),
            changed: Box::new(|| {}),
        })
    };
    f.providers = login(f.dir.path(), &f.vault, &f.runtime);
    let id = f.add("https://models.example.test/v1", false);
    for name in ["MUYA_MODEL_RUN", "PI_CODING_AGENT_DIR"] {
        let before = f.disk();
        let e = f.edit(&id, json!({"provider": {"envNames": [name]}})).unwrap_err();
        assert!(e.starts_with("BAD_FIELD: \"envNames\""), "{e}");
        assert_eq!(f.disk(), before);
    }
    // Found by value: every such name is removed, only the foreign one is recorded.
    assert_eq!(f.providers.hidden_env(), ["MUYA_BACKGROUND", "OTHER_NAME", "PI_CODING_AGENT_DIR"]);
    assert_eq!(f.view(&id)["envNames"], json!(["OTHER_NAME"]));
    f.edit_on_disk(|p| p["envNames"] = json!(["MUYA_BACKGROUND", "PI_CODING_AGENT_DIR", "EXAMPLE_KEY"]));
    f.lock();
    f.providers = login(f.dir.path(), &f.vault, &f.runtime);
    assert_eq!(f.view(&id)["state"], "locked", "the file is still read");
    assert_eq!(f.providers.hidden_env(), ["EXAMPLE_KEY"]);
}

/// A manager whose answers take until the test lets them go.
struct Stuck {
    /// Which of the two calls is held.
    hold: &'static str,
    entered: Mutex<std::sync::mpsc::Sender<()>>,
    release: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl Stuck {
    fn wait(&self, call: &str) {
        if self.hold == call {
            let _ = self.entered.lock().unwrap().send(());
            let _ = self.release.lock().unwrap().recv_timeout(Duration::from_secs(5));
        }
    }
}

impl Runs for Stuck {
    fn using(&self, _: &str) -> Vec<String> {
        self.wait("using");
        vec!["Sums".into()]
    }
    fn close(&self, _: &str) {
        self.wait("close");
    }
}

#[test]
fn lock_and_end_access_do_not_wait_for_the_manager() {
    for hold in ["close", "using"] {
        let f = fx();
        let id = f.add("https://models.example.test/v1", false);
        let (entered, inside) = std::sync::mpsc::channel();
        let (release, held) = std::sync::mpsc::channel();
        f.providers.set_runs(Arc::new(Stuck { hold, entered: Mutex::new(entered), release: Mutex::new(held) }));
        let providers = f.providers.clone();
        // Neither call touches the vault file, whose path this thread does not have.
        let operator = std::thread::spawn(move || {
            inside.recv_timeout(Duration::from_secs(5)).unwrap();
            let at = Instant::now();
            providers.operator_locked();
            providers.end_access();
            let took = at.elapsed();
            let _ = release.send(());
            took
        });
        f.providers.remove(&id, true).unwrap();
        let took = operator.join().unwrap();
        assert!(took < Duration::from_secs(2), "{hold}: Lock waited {took:?}");
    }
}

#[test]
fn a_key_that_could_not_be_deleted_is_deleted_at_the_next_unlock() {
    let entry = |f: &Fx, id: &str| credstore::model_secret(&f.vault, id).unwrap();
    // `returns`: the record is put back from outside before the unlock.
    for returns in [false, true] {
        let mut f = fx();
        let id = f.add("https://models.example.test/v1", false);
        assert!(!std::fs::read_to_string(f.file()).unwrap().contains("keysToDelete"));
        f.edit_on_disk(|p| p["approval"] = json!("pending"));
        let pending: Value = serde_json::from_slice(&std::fs::read(f.file()).unwrap()).unwrap();
        f.restart();
        // Removed while the store is locked, so its entry stays for now.
        f.providers.reject(&id).unwrap();
        let mut left: Value = serde_json::from_slice(&std::fs::read(f.file()).unwrap()).unwrap();
        assert_eq!(left["keysToDelete"], json!([id]));
        if returns {
            left["providers"] = pending["providers"].clone();
            std::fs::write(f.file(), left.to_string()).unwrap();
            f.restart();
        }
        f.unlock();
        assert_eq!(entry(&f, &id).is_some(), returns);
        assert!(!std::fs::read_to_string(f.file()).unwrap().contains("keysToDelete"));
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn a_copied_entry_is_not_used_after_the_operator_locked_again() {
    let f = fx();
    f.add("https://models.example.test/v1", false);
    credstore::add_credential(&f.vault, "other".into(), String::new(), "token".into(), "value-of-the-entry".into()).unwrap();
    let entry = credstore::list_meta(&f.vault).unwrap().pop().unwrap().id;
    // The look-up of the address waits for this file, after the entry was copied.
    let names = f.dir.path().join("dns.json");
    std::fs::remove_file(&names).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(&names).status().unwrap().success());
    let draft = json!({"provider": {"name": "Draft", "api": "openai-completions", "baseUrl": "http://drafts.example.test/v1", "plainHttp": true,
        "models": [{"id": "example-model"}]}, "keyFrom": entry});
    let (providers, folder) = (f.providers.clone(), f.dir.path().to_owned());
    let tested = std::thread::spawn(move || {
        credstore::test_use_folder(&folder);
        providers.trial(serde_json::from_value(draft).unwrap(), true, false).map(|_| ())
    });
    let mut reader = std::fs::OpenOptions::new().write(true).open(&names).unwrap();
    f.lock();
    reader.write_all(br#"{"drafts.example.test":["10.0.0.5"]}"#).unwrap();
    drop(reader);
    let refused = tested.join().unwrap().unwrap_err();
    assert!(refused.starts_with("VAULT_LOCKED"), "{refused}");
}

#[test]
fn only_well_formed_ids_and_no_more_than_the_providers_are_queued_for_deletion() {
    let mut f = fx();
    let id = |n: usize| format!("muya-gone-{n:012x}");
    let mut list = vec!["".into(), "other-entry".into(), "muya-gone-XYZ".into(), id(0), id(0)];
    list.extend((1..MAX_PROVIDERS + 8).map(id));
    std::fs::write(f.file(), json!({"schema": 1, "keysToDelete": list}).to_string()).unwrap();
    f.restart();
    // Locked, so nothing is deleted yet; any change writes what was kept.
    f.providers.claude_sign_in(true).unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(f.file()).unwrap()).unwrap();
    assert_eq!(saved["keysToDelete"], json!((0..MAX_PROVIDERS).map(id).collect::<Vec<_>>()));
}

#[test]
fn a_queued_deletion_is_done_at_once_while_the_vault_is_open() {
    let mut f = fx();
    let id = f.add("https://models.example.test/v1", false);
    // Long expired, so the next look at the file drops it and queues its entry.
    f.edit_on_disk(|p| {
        p["approval"] = json!("pending");
        p["createdAt"] = json!(1);
    });
    let _ = std::fs::remove_file(f.state().join("model.sock"));
    f.providers = open(f.dir.path(), &f.vault, &f.runtime);
    assert!(f.view(&id).is_null());
    assert!(credstore::model_secret(&f.vault, &id).unwrap().is_none(), "the entry stayed until an unlock");
    assert!(!std::fs::read_to_string(f.file()).unwrap().contains("keysToDelete"));
}

#[test]
fn a_repeated_proposal_changes_nothing_and_a_changed_one_waits_ten_seconds() {
    let f = fx();
    let told = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = told.clone();
    let _ = std::fs::remove_file(f.state().join("model.sock"));
    let providers = Providers::open(Config {
        state_dir: f.state(),
        audit_dir: f.dir.path().join("audit"),
        vault: f.vault.clone(),
        proxy: f.providers.proxy().clone(),
        shell: Box::new(ShellProxy::default),
        login: Box::new(Vec::new),
        claude: Box::new(|| json!({"signedIn": false})),
        changed: Box::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }),
    });
    let draft = |note: &str| json!({"name": "Example proxy", "api": "openai-completions", "url": "https://models.example.test/v1", "models": [{"id": "example-model"}], "note": note});
    let propose = |note: &str, session: &str| providers.propose(&draft(note), session, "docs tab");
    let state = || (f.disk(), f.audit(), told.load(std::sync::atomic::Ordering::SeqCst));
    let id = propose("first", "sess-A").unwrap().id;
    let before = state();
    let again = propose("first", "sess-A").unwrap();
    assert!(again.id == id && !again.news);
    assert_eq!(state(), before, "the same proposal again changed something");

    assert!(!propose("second", "sess-A").unwrap().news, "a change is not told again");
    assert_ne!(state(), before, "the change was not stored or did not refresh the page");
    let before = state();
    let refused = propose("third", "sess-A").unwrap_err();
    assert!(refused.starts_with("LIMIT: ") && refused.contains("every 10 seconds"), "{refused}");
    assert_eq!(state(), before);
    assert!(!propose("second", "sess-A").unwrap().news, "the same again is no change");
    providers.lock().skew = CHANGE_EVERY_TEST;
    assert!(!propose("third", "sess-A").unwrap().news);
}

#[test]
fn a_waiting_proposal_is_changed_five_times_and_then_waits_for_the_operator() {
    let f = fx();
    let _ = std::fs::remove_file(f.state().join("model.sock"));
    let open_again = || {
        Providers::open(Config {
            state_dir: f.state(),
            audit_dir: f.dir.path().join("audit"),
            vault: f.vault.clone(),
            proxy: f.providers.proxy().clone(),
            shell: Box::new(ShellProxy::default),
            login: Box::new(Vec::new),
            claude: Box::new(|| json!({"signedIn": false})),
            changed: Box::new(|| {}),
        })
    };
    let draft = |name: &str, note: String| json!({"name": name, "api": "openai-completions", "url": "https://models.example.test/v1", "models": [{"id": "example-model"}], "note": note});
    let mut providers = open_again();
    let first = providers.propose(&draft("Example proxy", "0".into()), "sess-A", "tab").unwrap();
    assert!(first.news);
    for n in 1..=5 {
        providers.lock().skew = CHANGE_EVERY_TEST * n;
        // A restart of the daemon in the middle keeps the count.
        if n == 3 {
            providers = open_again();
        }
        // Another writing of the name is the same proposal.
        let name = if n % 2 == 0 { "EXAMPLE PROXY" } else { "Example proxy" };
        assert!(!providers.propose(&draft(name, n.to_string()), "sess-A", "tab").unwrap().news, "{n}");
    }
    providers.lock().skew = CHANGE_EVERY_TEST * 9;
    let refused = providers.propose(&draft("Example proxy", "6".into()), "sess-A", "tab").unwrap_err();
    assert!(refused.starts_with("LIMIT: ") && refused.contains("5 times"), "{refused}");
    providers = open_again();
    assert!(providers.propose(&draft("Example proxy", "7".into()), "sess-A", "tab").unwrap_err().starts_with("LIMIT: "));
    // The operator decides; only then is the name free again.
    providers.reject(&first.id).unwrap();
    assert!(providers.propose(&draft("Example proxy", "8".into()), "sess-A", "tab").unwrap().news);
}

#[test]
fn a_key_is_known_in_any_case_and_after_a_mark() {
    let f = fx();
    let draft = |note: &str| json!({"name": "Example proxy", "api": "openai-completions", "url": "https://asia-southeast1-aiplatform.example.test/v1", "models": [{"id": "example-model"}], "note": note});
    // Made up, and put together here so that no scanner takes them for real.
    let body = ["Qa7Lm2Zx9", "Kd4Tn8Vb3Rw"].concat();
    let aws = ["IOSFODNN", "7EXAMPLE"].concat();
    let mut keys: Vec<String> = ["sk-", "sk_", "rk_", "ghp_", "gho_", "ghs_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "AIza", "hf_"]
        .iter()
        .flat_map(|p| [format!("{}{body}", p.to_lowercase()), format!("{}{body}", p.to_uppercase())])
        .collect();
    keys.extend(["AKIA", "ASIA", "akia", "asia"].iter().map(|p| format!("{p}{aws}")));
    keys.extend(["bearer ", "BASIC ", "Basic  "].iter().map(|p| format!("{p}{body}")));
    keys.push(["-----begin", " private key"].concat());
    keys.push(["eyJhbGci", "eyJzdWIi", "c2ln"].join("."));
    for (at, key) in keys.iter().enumerate() {
        for mark in ["", "x ", ".", "-", "_", "*", "!", "%", "+", "~", "\\", "/", "="] {
            // Written as §7.2 has it at the start of a value: refused by the old rule already.
            let note = format!("see {mark}{key}.");
            let got = f.providers.propose(&draft(&note), "sess-A", "a");
            assert!(got.as_ref().is_err_and(|e| e.starts_with("LOOKS_LIKE_A_KEY")), "key {at} after {mark:?}: {got:?}");
        }
    }
    let cut = ["Qa7Lm2Zx9K-", "d4Tn8Vb3R"].concat();
    let mut more: Vec<String> = ["GLPAT-", ".glpat-", ".ghp_", "_XOXB-"].iter().map(|p| format!("{p}{cut}")).collect();
    more.push(["note-----BEGIN", " private key"].concat());
    for (at, key) in more.iter().enumerate() {
        let got = f.providers.propose(&draft(&format!("see {key}")), "sess-A", "a");
        assert!(got.as_ref().is_err_and(|e| e.starts_with("LOOKS_LIKE_A_KEY")), "cut key {at}: {got:?}");
    }
    assert!(!f.file().exists());
    let ids = [
        "gpt-4o-mini-2024-07-18", "claude-3-5-sonnet-20241022", "anthropic.claude-3-5-sonnet-20241022-v2:0", "us.meta.llama3-2-90b-instruct-v1:0",
        "meta-llama/Llama-3.3-70B-Instruct-Turbo", "hf.co/bartowski/Llama-3.2-3B-Instruct-GGUF:Q4_K_M", "hf:mistralai/Mistral-7B-Instruct-v0.3",
        "accounts/fireworks/models/llama-v3p1-405b-instruct", "deepseek/deepseek-r1-distill-llama-70b", "qwen2.5-coder:32b-instruct-q4_K_M",
        "gemini-2.0-flash-thinking-exp-01-21", "@cf/meta/llama-3.1-8b-instruct", "ft:gpt-4o-mini-2024-07-18:org::abc123", "asia-pacific-model",
        "vendor/asia-southeast1-model", "x-hf_transformers-v4", "nvidia/llama-3.1-nemotron-70b-instruct", "Qwen/Qwen2.5-72B-Instruct",
    ];
    let mut plain = draft("A basic llama3.1-70b-instruct model on asia-northeast1-aiplatform.googleapis.com, task-runner and risk_free");
    plain["name"] = json!("Asia basic reasoning");
    plain["models"] = ids.iter().map(|id| json!({ "id": id })).collect();
    f.providers.propose(&plain, "sess-A", "a").unwrap();
}

/// A host written with look-alike letters is shown in its ASCII form, however it got into the file.
#[test]
fn a_host_with_letters_outside_ascii_is_shown_as_punycode() {
    let f = fx();
    let _ = std::fs::remove_file(f.state().join("model.sock"));
    let open_again = || {
        Providers::open(Config {
            state_dir: f.state(),
            audit_dir: f.dir.path().join("audit"),
            vault: f.vault.clone(),
            proxy: f.providers.proxy().clone(),
            shell: Box::new(ShellProxy::default),
            login: Box::new(Vec::new),
            claude: Box::new(|| json!({"signedIn": false})),
            changed: Box::new(|| {}),
        })
    };
    // The third letter is Cyrillic.
    let (lookalike, ascii) = ("https://ex\u{430}mple.example.test/v1", "https://xn--exmple-4nf.example.test/v1");
    let providers = open_again();
    let id = providers.propose(&json!({"name": "Example proxy", "api": "openai-completions", "url": lookalike, "models": [{"id": "example-model"}]}), "sess-A", "tab").unwrap().id;
    let shown = |p: &Providers| p.get(vec![])["providers"].as_array().unwrap().iter().find(|v| v["id"] == id.as_str()).unwrap()["baseUrl"].clone();
    assert_eq!(shown(&providers), ascii);
    let stored = std::fs::read_to_string(f.file()).unwrap();
    assert!(stored.contains(ascii), "{stored}");
    std::fs::write(f.file(), stored.replace(ascii, lookalike)).unwrap();
    assert_eq!(shown(&open_again()), ascii);
}

mod adding {
    use super::*;
    use crate::background::handed::{agent_key, MAX_HANDED};

    /// An open store with the entry "gateway-key"; agents may add on their own.
    fn open_fx() -> Fx {
        let f = fx();
        credstore::add_credential(&f.vault, "gateway-key".into(), String::new(), "api_key".into(), KEY.into()).unwrap();
        f.providers.set_agents_add(true).unwrap();
        f
    }

    fn who(owner: &str, list: Option<&str>) -> Adder {
        Adder { owner: owner.into(), label: "docs tab".into(), caller: owner.into(), list: list.map(agent_key) }
    }

    fn wish(name: &str) -> Value {
        json!({"name": name, "api": "openai-completions", "url": "http://127.0.0.1:9/v1", "models": [{"id": "example-model"}], "secret": "gateway-key"})
    }

    fn plan(f: &Fx, name: &str, who: &Adder) -> Result<Box<Plan>, String> {
        match f.providers.plan(&wish(name), who)? {
            Planned::Check(plan) => Ok(plan),
            Planned::Ready { id, .. } => Err(format!("READY {id}")),
            Planned::Proposed(_) => Err("PROPOSED".into()),
        }
    }

    fn put(f: &Fx, name: &str, who: &Adder) -> Result<String, String> {
        f.providers.add_checked(*plan(f, name, who)?, Map::new(), json!({"at": 1, "checks": [{"check": 2, "outcome": "passed"}, {"check": 3, "outcome": "passed"}]})).map(|(id, _)| id)
    }

    #[test]
    fn ac8_agents_add_at_most_sixteen_providers() {
        let f = open_fx();
        for n in 0..MAX_ADDED {
            put(&f, &format!("Gateway {n}"), &who("sess-A", None)).unwrap();
        }
        assert!(plan(&f, "One more", &who("sess-B", None)).err().unwrap().starts_with("LIMIT"));
        // Two checks that ran side by side cannot pass the limit either.
        f.providers.remove(&f.providers.get(vec![])["providers"][0]["id"].as_str().unwrap().to_string(), false).unwrap();
        let (a, b) = (plan(&f, "a", &who("s", None)).unwrap(), plan(&f, "b", &who("s", None)).unwrap());
        assert!(f.providers.add_checked(*a, Map::new(), json!({})).is_ok());
        assert!(f.providers.add_checked(*b, Map::new(), json!({})).unwrap_err().starts_with("LIMIT"));
    }

    #[test]
    fn ac9_a_handed_entry_lasts_a_day_and_no_other_is_named() {
        let f = open_fx();
        credstore::add_credential(&f.vault, "other".into(), String::new(), "api_key".into(), "SENTINEL-OTHER".into()).unwrap();
        let (h, key) = (f.providers.handed(), agent_key("one"));
        h.give(&key, h.resolve(&["gateway-key".into()]).unwrap()).unwrap();
        assert!(plan(&f, "Gateway", &who("s", Some("one"))).is_ok());
        assert!(h.value(&key, "other").unwrap_err().starts_with("FORBIDDEN"));
        assert!(plan(&f, "Gateway", &who("s", Some("two"))).err().unwrap().starts_with("FORBIDDEN"), "another agent's list");
        let checked = plan(&f, "Gateway", &who("s", Some("one"))).unwrap();
        h.skip_ms(24 * 60 * 60 * 1000 + 1);
        assert!(f.providers.add_checked(*checked, Map::new(), json!({})).unwrap_err().starts_with("CHANGED"), "it ended during the check");
        assert!(plan(&f, "Gateway", &who("s", Some("one"))).err().unwrap().contains("hand them on again"));
        assert!(h.masks().is_empty(), "no copy outlives its list");
        let many: Vec<String> = (0..=MAX_HANDED).map(|n| format!("e{n}")).collect();
        for m in &many {
            credstore::add_credential(&f.vault, m.clone(), String::new(), "api_key".into(), "SENTINEL-MANY".into()).unwrap();
        }
        assert!(h.resolve(&many).unwrap_err().starts_with("LIMIT"));
    }

    #[test]
    fn ac11_what_was_added_over_an_idle_lock_is_written_at_the_unlock_and_lost_at_a_lock() {
        for operator in [false, true] {
            let f = open_fx();
            let (h, me) = (f.providers.handed(), who("s", Some("one")));
            h.give(&agent_key("one"), h.resolve(&["gateway-key".into()]).unwrap()).unwrap();
            f.lock();
            assert!(plan(&f, "Tab", &who("s", None)).err().unwrap().starts_with("VAULT_LOCKED"), "a tab needs the open store");
            let id = put(&f, "Gateway", &me).unwrap();
            assert_eq!(f.providers.waiting_keys(), 1);
            if operator {
                f.providers.operator_locked();
                assert_eq!(f.providers.waiting_keys(), 0);
                assert!(put(&f, "Second", &me).is_err());
                f.unlock();
                assert_eq!(f.view(&id)["state"], "needs_key");
                // The same call adds it again, under the same id.
                assert_eq!(put(&f, "Gateway", &me).unwrap(), id);
            } else {
                f.unlock();
            }
            assert_eq!((f.providers.waiting_keys(), f.view(&id)["state"].as_str()), (0, Some("ready")));
        }
    }

    #[test]
    fn ac11_without_the_operators_choice_no_copy_is_kept() {
        let f = open_fx();
        f.providers.set_agents_add(false).unwrap();
        let h = f.providers.handed();
        h.give(&agent_key("one"), h.resolve(&["gateway-key".into()]).unwrap()).unwrap();
        assert!(h.masks().is_empty());
        f.lock();
        assert!(h.value(&agent_key("one"), "gateway-key").unwrap_err().starts_with("VAULT_LOCKED"));
    }

    #[test]
    fn ac12_an_operators_lock_between_the_check_and_the_save_counts_even_when_it_is_open_again() {
        let f = open_fx();
        let checked = plan(&f, "Gateway", &who("s", None)).unwrap();
        f.lock();
        f.providers.operator_locked();
        f.unlock();
        assert!(f.providers.add_checked(*checked, Map::new(), json!({})).unwrap_err().starts_with("VAULT_LOCKED"));
        assert!(f.providers.get(vec![])["providers"].as_array().unwrap().is_empty());
    }

    #[test]
    fn ac14_only_its_session_and_the_operator_get_a_grant_until_it_is_shared() {
        let f = open_fx();
        let id = put(&f, "Gateway", &who("sess-A", None)).unwrap();
        let grant = |owner: &str| f.providers.grant(&id, "example-model", "run-1", owner).map(drop).map_err(|r| r.text);
        assert!(grant("sess-A").is_ok() && grant("").is_ok());
        assert!(grant("sess-B").unwrap_err().contains("Use for all agents"));
        assert!(!f.providers.agent_list("sess-B").to_string().contains(&id));
        f.providers.share(&id).unwrap();
        assert!(grant("sess-B").is_ok());
    }

    /// The record types of 5.0.28, word for word where a field counts for reading.
    #[derive(serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Old28 {
        id: String,
        name: String,
        #[serde(default)]
        approval: Approval,
        enabled: bool,
        api: String,
        base_url: String,
        auth: String,
        #[serde(default)]
        header_names: Vec<String>,
        network: String,
        #[serde(default)]
        plain_http: bool,
        #[serde(default)]
        models: Vec<Model>,
        #[serde(default)]
        compat: Map<String, Value>,
        #[serde(default)]
        env_names: Vec<String>,
        source: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proposed_by: Option<ProposedBy>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_test: Option<Value>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        key_stored: bool,
        created_at: u64,
        changed_at: u64,
    }

    #[derive(Default, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    struct OldFile {
        schema: u64,
        providers: Vec<Old28>,
        pi_default_model: String,
        default_lost: bool,
        claude_user_sign_in: bool,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        keys_to_delete: Vec<String>,
    }

    #[test]
    fn ac19_the_file_is_read_by_5_0_28_and_what_that_writes_is_read_here() {
        let f = open_fx();
        let id = put(&f, "Gateway", &who("sess-A", None)).unwrap();
        f.providers.get(vec![]);
        let at = f.file();
        let old: OldFile = serde_json::from_str(&std::fs::read_to_string(&at).unwrap()).expect("5.0.28 reads it");
        assert_eq!((old.providers[0].id.as_str(), old.providers[0].enabled, old.providers[0].key_stored), (id.as_str(), true, true));
        std::fs::write(&at, serde_json::to_string(&old).unwrap()).unwrap();
        let again = open(f.dir.path(), &f.vault, &f.runtime);
        again.unlocked();
        let v = again.get(vec![])["providers"][0].clone();
        assert_eq!((v["id"].as_str(), v["state"].as_str()), (Some(id.as_str()), Some("ready")), "{v}");
        // That version noted no author, so the provider is the operator's now.
        assert!(v["addedBy"].is_null(), "{v}");
    }
}

#[test]
fn reach3_config_is_read_once_and_keep_off_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    credstore::test_use_folder(dir.path());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let vault = Arc::new(CredStore::default());
    let file = dir.path().join("state/agent-config.json");
    let p = open(dir.path(), &vault, &rt);
    assert!(p.get(vec![])["defaultTools"].is_null());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, json!({"schema": SCHEMA, "defaultTools": ["ssh", "all", "mcp", "mcp"]}).to_string()).unwrap();
    assert!(p.default_tools().is_none());
    let p = open(dir.path(), &vault, &rt);
    assert_eq!(p.get(vec![])["defaultTools"], json!(["mcp"]));
    p.set_default_tools(vec![]).unwrap();
    let reopened = open(dir.path(), &vault, &rt);
    assert_eq!(reopened.get(vec![])["defaultTools"], json!([]));
}
