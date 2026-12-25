//! `background.config.*` through the daemon's Rpc socket (docs/prd-agent-model-providers.md §7.1): the example answers
//! of `fixtures/config-rpc/`, the app-only rule, the lock behaviour and the audit lines. Throwaway `HOME`, no network
//! but loopback. `cargo test -p muyad --features test-hooks --test model_providers_rpc`.
#![cfg(feature = "test-hooks")]

mod common;
#[path = "common/model_rig.rs"]
mod rig;

use common::App;
use muya_core::background::manager::{Config as Agents, Manager};
use muya_core::background::model_proxy::{ModelProxy, Seams, ShellProxy};
use muya_core::background::pi_setup::{PiHome, PiSetup};
use muya_core::background::providers::{Config, Providers, Runs};
use muya_core::credstore::{self, CredStore};
use muyad::rpc_bridge::Caller;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

const ID: &str = "muya-example-7f3a91c04b2d";
const METHODS: [&str; 10] = ["get", "save", "remove", "enable", "setDefault", "endAccess", "place", "approve", "reject", "testStatus"];

fn example(name: &str) -> Value {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config-rpc").join(name);
    serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
}

struct Fixture {
    m: Arc<muyad::Muyad>,
    app: App,
    providers: Arc<Providers>,
    vault: Arc<CredStore>,
    manager: Arc<Manager>,
    dir: tempfile::TempDir,
    _runtime: tokio::runtime::Runtime,
    /// One vault per `HOME`, and one `HOME` per test binary.
    _one: MutexGuard<'static, ()>,
}

/// A daemon with the real Rpc; `records`: what `agent-config.json` holds when it starts.
fn fixture(records: Option<Value>) -> Fixture {
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    common::fake_home();
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let _ = std::fs::remove_file(home.join(".claude/muya-ssh-vault.enc"));
    let dir = rig::short_dir();
    let state = dir.path().join("state");
    std::fs::create_dir(&state).unwrap();
    if let Some(records) = records {
        std::fs::write(state.join("agent-config.json"), records.to_string()).unwrap();
    }
    std::fs::write(dir.path().join("dns.json"), r#"{"models.example.test":["10.0.0.5"]}"#).unwrap();
    let vault = Arc::new(CredStore::default());
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let m = muyad::Muyad::offline(&dir.path().join("p.sock"), "test");
    m.set_claude_ids(|_| Default::default());
    let weak = Arc::downgrade(&m);
    let providers = Providers::open(Config {
        state_dir: state.clone(),
        audit_dir: dir.path().join("audit"),
        vault: vault.clone(),
        proxy: ModelProxy::with_seams(&state, runtime.handle().clone(), Seams { dns: Some(dir.path().join("dns.json")), ..Default::default() }).unwrap(),
        shell: Box::new(ShellProxy::default),
        login: Box::new(Vec::new),
        claude: Box::new(|| json!({"signedIn": true})),
        changed: Box::new(move || {
            if let Some(m) = weak.upgrade() {
                let _ = m.emit_event("background-config-changed", &Value::Null);
            }
        }),
    });
    let manager = Manager::open(Agents::standard(&state), || {});
    let pi = PiSetup::new(PiHome::new(&state.join("pi")), || {});
    let crews = muya_core::background::crew_run::Crews::open(muya_core::background::crew_run::Config::standard(&state), manager.clone(), || {});
    m.set_rpc(
        muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client())
            .with_muyad(Arc::downgrade(&m))
            .with_vault(vault.clone())
            .with_background(manager.clone(), crews, pi)
            .with_providers(providers.clone()),
    );
    let app = App::connect(&m, muya_proto::PROTO_MINOR);
    Fixture { m, app, providers, vault, manager, dir, _runtime: runtime, _one: one }
}

impl Fixture {
    fn rpc(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.app.rpc(method, &params.to_string())
    }

    fn config(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.rpc(&format!("background.config.{method}"), params)
    }

    fn set_up_vault(&mut self) {
        self.rpc("vault.init", json!({"master": "pw"})).unwrap();
    }

    fn audit(&self) -> Vec<Value> {
        let files = std::fs::read_dir(self.dir.path().join("audit")).into_iter().flatten().flatten();
        files.flat_map(|f| std::fs::read_to_string(f.path()).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect::<Vec<Value>>()).collect()
    }

    fn files(&self) -> Vec<u8> {
        std::fs::read(self.dir.path().join("state/agent-config.json")).unwrap_or_default()
    }
}

/// Ids, `rev` and times of a provider, as the example files have them.
fn fixed(mut v: Value) -> Value {
    for (field, to) in [("id", json!(ID)), ("rev", json!("b1946ac92492d234")), ("createdAt", json!(1_798_070_400_000u64)), ("changedAt", json!(1_798_070_400_000u64))] {
        assert!(!v[field].is_null(), "{field} missing");
        v[field] = to;
    }
    v
}

struct Sums;

impl Runs for Sums {
    fn using(&self, _: &str) -> Vec<String> {
        vec!["Sums".into()]
    }
    fn close(&self, _: &str) {}
}

#[test]
fn ac66_the_answers_equal_the_example_files() {
    let mut f = fixture(None);
    assert_eq!(f.config("get", json!({})).unwrap(), example("get-empty.json"));
    f.set_up_vault();
    let mut answer = f.config("save", example("save-new.request.json")).unwrap();
    let (id, rev) = (answer["provider"]["id"].clone(), answer["provider"]["rev"].clone());
    answer["provider"] = fixed(answer["provider"].take());
    assert_eq!(answer, example("save-new.answer.json"));
    assert_eq!(f.config("place", json!({"id": id})).unwrap(), example("place.json"));
    let mut edit = example("save-edit.request.json");
    (edit["id"], edit["shown"]) = (id.clone(), rev);
    assert_eq!(f.config("save", edit.clone()).unwrap()["provider"]["name"], "New name");
    assert!(f.config("save", edit).unwrap_err().starts_with("CHANGED: "));
    let grant = f.providers.grant(id.as_str().unwrap(), "example-model", "run-1", "").unwrap();
    assert_eq!(f.config("testStatus", json!({})).unwrap(), example("testStatus.json"));
    drop(grant);
    for (method, params) in [("enable", json!({"id": id, "on": false})), ("setDefault", json!({"model": ""})), ("endAccess", json!({})), ("remove", json!({"id": id}))] {
        if method == "remove" {
            f.rpc("vault.unlock", json!({"master": "pw"})).unwrap();
        }
        assert_eq!(f.config(method, params).unwrap(), json!({}), "{method}");
    }
}

#[test]
fn ac66_get_with_a_proposed_provider_equals_the_example() {
    let record = json!({"id": ID, "name": "Example proxy", "approval": "approved", "enabled": true, "api": "openai-completions",
        "baseUrl": "https://models.example.test/v1", "auth": "bearer", "headerNames": ["x-team"], "network": "auto", "plainHttp": false,
        "models": [{"id": "example-model", "name": "Example model", "contextWindow": 128000, "maxTokens": 16384, "reasoning": false, "images": false}],
        "compat": {"maxTokensField": "max_tokens"}, "envNames": ["EXAMPLE_KEY"], "source": "agent",
        "proposedBy": {"session": "docs tab", "at": 1_798_070_400_000u64, "note": "The proxy this tab uses"},
        "lastTest": {"at": 1_798_070_460_000u64, "checks": [{"check": 1, "outcome": "passed"}, {"check": 2, "outcome": "failed", "text": "The key was rejected."}]},
        "createdAt": 1_798_070_400_000u64, "changedAt": 1_798_070_400_000u64});
    let mut f = fixture(Some(json!({"schema": 1, "providers": [record]})));
    f.set_up_vault();
    let shown = f.config("get", json!({})).unwrap()["providers"][0]["rev"].clone();
    f.config("approve", json!({"id": ID, "shown": shown, "place": "internal network", "key": "dummy-key", "headers": {"x-team": "dummy-team"}})).unwrap();
    f.config("setDefault", json!({"model": format!("{ID}/example-model")})).unwrap();
    f.manager.roles().set("recheck", serde_json::from_value(json!({"piModel": "openai/example-large"})).unwrap()).unwrap();
    f.providers.set_runs(Arc::new(Sums));
    let mut got = f.config("get", json!({})).unwrap();
    got["providers"][0] = fixed(got["providers"][0].take());
    assert_eq!(got, example("get.json"));
    assert!(!got.to_string().contains("dummy"));
}

#[test]
fn only_the_app_reaches_the_provider_settings() {
    let mut f = fixture(None);
    let mut agent = App::connect_as(&f.m, muya_proto::PROTO_MINOR, Caller::Agent);
    f.set_up_vault();
    let id = f.config("save", example("save-new.request.json")).unwrap()["provider"]["id"].clone();
    let before = f.files();
    for method in METHODS {
        let method = format!("background.config.{method}");
        let params = json!({"id": id, "on": false, "model": "", "provider": {"name": "Planted"}}).to_string();
        assert_eq!(agent.rpc(&method, &params).unwrap_err(), format!("BadRequest: {method} is app-only"));
    }
    assert_eq!(f.files(), before);
    assert!(f.config("get", json!({})).is_ok(), "the app is answered");
}

#[test]
fn a_bad_request_is_answered_without_quoting_it() {
    let mut f = fixture(None);
    for params in [r#"{"key": 4711001}"#, r#"{"key": "SENTINEL-KEY-4711", "unknown": 1}"#, "not json SENTINEL-KEY-4711"] {
        let e = f.app.rpc("background.config.save", params).unwrap_err();
        assert!(e.starts_with("BAD_FIELD: \"params\"") && !e.contains("4711"), "{e}");
    }
}

#[test]
fn ac57_key_from_copies_the_entry_and_nothing_shows_it() {
    let mut f = fixture(None);
    let provider = rig::Provider::start(f.dir.path(), "fake", None);
    f.set_up_vault();
    let entry = f.rpc("vault.add", json!({"label": "proxy key", "secretKind": "token", "secret": rig::KEY})).unwrap();
    let entry = entry["id"].as_str().unwrap().to_string();
    let url = format!("http://127.0.0.1:{}/v1", provider.port);
    let saved = f
        .config("save", json!({"provider": {"name": "Example proxy", "api": "openai-completions", "baseUrl": url, "models": [{"id": rig::MODEL}]}, "keyFrom": entry}))
        .unwrap();
    let id = saved["provider"]["id"].as_str().unwrap().to_string();
    let grant = f.providers.grant(&id, rig::MODEL, "run-1", "").unwrap();
    grant.bind(std::process::id() as i32).unwrap();
    let body = json!({"model": rig::MODEL, "stream": true, "messages": [{"role": "user", "content": "hello"}]}).to_string();
    let got = rig::post(f.providers.proxy().socket(), &format!("/m/{id}/chat/completions"), &["content-type: application/json"], body.as_bytes()).unwrap();
    assert_eq!(got.status, 200, "{}", got.text());
    let asked = provider.of("request");
    assert_eq!(asked[0]["headers"]["authorization"], format!("Bearer {}", rig::KEY), "{asked:?}");
    let get = f.config("get", json!({})).unwrap();
    f.app.pump(std::time::Duration::from_millis(200));
    assert!(!format!("{saved}{get}{:?}", f.app.events).contains("SENTINEL"));
    assert!(f.app.events.iter().any(|(name, payload)| name == "background-config-changed" && payload == "null"));
    let line = f.audit().pop().unwrap();
    assert_eq!((line["tool"].as_str(), line["provider"].as_str(), line["keyFrom"].as_bool()), (Some("model_provider.add"), Some(id.as_str()), Some(true)));
    let all = serde_json::to_string(&f.audit()).unwrap();
    assert!(!all.contains("SENTINEL") && !all.contains("127.0.0.1") && !all.contains(&entry), "{all}");
}

#[test]
fn each_change_writes_one_audit_line_with_names_only() {
    let mut f = fixture(None);
    f.set_up_vault();
    let id = f.config("save", example("save-new.request.json")).unwrap()["provider"]["id"].clone();
    let rev = f.config("get", json!({})).unwrap()["providers"][0]["rev"].clone();
    f.config("save", json!({"id": id, "shown": rev, "provider": {"name": "New name"}, "headers": {"x-team": "dummy-other"}})).unwrap();
    f.config("enable", json!({"id": id, "on": false})).unwrap();
    f.config("remove", json!({"id": id})).unwrap();
    let lines = f.audit();
    let tools: Vec<&str> = lines.iter().map(|l| l["tool"].as_str().unwrap()).collect();
    assert_eq!(tools, ["model_provider.add", "model_provider.edit", "model_provider.enable", "model_provider.remove"]);
    assert_eq!(lines[1]["changed"], json!(["name", "vault"]));
    assert!(!serde_json::to_string(&lines).unwrap().contains("dummy"));
}

#[test]
fn ac54_ac64_the_apps_lock_and_end_access_go_through() {
    let mut f = fixture(None);
    f.set_up_vault();
    let mut request = example("save-new.request.json");
    request["keepWhileLocked"] = json!(true);
    let id = f.config("save", request).unwrap()["provider"]["id"].as_str().unwrap().to_string();
    let status = |f: &mut Fixture| f.config("testStatus", json!({})).unwrap();
    let start = |f: &Fixture| f.providers.grant(&id, "example-model", "run-1", "").map_err(|r| r.text);

    // Idle lock: the run and the held key stay, and a new run starts.
    let _run = start(&f).unwrap();
    assert!(muyad::vault_idle::check(&f.vault, &muyad::vault_idle::IdleClock::new(), std::time::Duration::from_secs(3600), std::time::Duration::from_secs(900), &Arc::downgrade(&f.m)));
    assert_eq!(status(&mut f), json!({"grants": 1, "heldKeys": 1, "waitingKeys": 0, "handedCopies": 0}));
    drop(start(&f).unwrap());
    f.config("endAccess", json!({})).unwrap();
    assert_eq!(status(&mut f), json!({"grants": 0, "heldKeys": 0, "waitingKeys": 0, "handedCopies": 0}));
    assert_eq!(start(&f).err().unwrap(), credstore::LOCKED_MSG);

    // The app's unlock takes the copy; its Lock drops it.
    f.rpc("vault.unlock", json!({"master": "pw"})).unwrap();
    assert_eq!(status(&mut f)["heldKeys"], 1);
    let _run = start(&f).unwrap();
    f.rpc("vault.lock", json!({})).unwrap();
    assert_eq!(status(&mut f), json!({"grants": 0, "heldKeys": 0, "waitingKeys": 0, "handedCopies": 0}));
    assert!(start(&f).is_err());

    // With the store open, end access also locks it.
    f.rpc("vault.unlock", json!({"master": "pw"})).unwrap();
    f.config("endAccess", json!({})).unwrap();
    assert!(!credstore::is_unlocked(&f.vault));
    assert_eq!(status(&mut f), json!({"grants": 0, "heldKeys": 0, "waitingKeys": 0, "handedCopies": 0}));
}

#[test]
fn ac3_the_apps_password_list_has_no_provider_entry() {
    let mut f = fixture(None);
    f.set_up_vault();
    f.config("save", example("save-new.request.json")).unwrap();
    let listed = f.rpc("vault.list", json!({})).unwrap().to_string();
    assert!(!listed.contains("muya-") && !listed.contains("Example proxy"), "{listed}");
}
