//! `background.config.import` through the daemon's Rpc socket (docs/prd-agent-model-providers.md §7.1, §7.8), with
//! made-up files of the three clients under a throwaway `HOME`. Nothing is sent anywhere.
//! `cargo test -p muyad --features test-hooks --test model_providers_import`.
#![cfg(feature = "test-hooks")]

mod common;
#[path = "common/model_rig.rs"]
mod rig;

use common::App;
use muya_core::background::model_proxy::{ModelProxy, Seams, ShellProxy};
use muya_core::background::providers::{Config, Providers};
use muya_core::credstore::CredStore;
use muyad::rpc_bridge::Caller;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// A sentinel that must reach no answer, log, audit line or vault.
const KEY: &str = "SENTINEL-KEY-4711";

struct Fixture {
    m: Arc<muyad::Muyad>,
    app: App,
    dir: tempfile::TempDir,
    _runtime: tokio::runtime::Runtime,
    /// One vault per `HOME`, and one `HOME` per test binary.
    _one: MutexGuard<'static, ()>,
}

fn write(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// The three clients under `home`, each with literal keys and a helper program that would leave `marker`.
fn client_files(home: &Path, marker: &Path) -> [PathBuf; 3] {
    let helper = home.join("helper.sh");
    write(&helper, &format!("#!/bin/sh\ntouch '{}'\necho {KEY}\n", marker.display()));
    std::fs::set_permissions(&helper, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let helper = helper.to_str().unwrap();
    let paths = [home.join(".codex/config.toml"), home.join(".config/opencode/opencode.json"), home.join(".claude/settings.json")];
    write(
        &paths[0],
        &format!(
            r#"model_provider = "example"
model = "example-model"
model_context_window = 128000

[model_providers.example]
name = "Example"
base_url = "https://models.example.test/v1"
env_key = "EXAMPLE_KEY"
experimental_bearer_token = "{KEY}-codex"

[model_providers.corp]
base_url = "https://corp.example.test/v1"
auth = {{ command = "{helper}" }}
"#
        ),
    );
    write(
        &paths[1],
        &json!({"provider": {"gateway": {"npm": "@ai-sdk/openai-compatible", "name": "Example gateway",
            "options": {"baseURL": "https://gateway.example.test/v1", "apiKey": format!("{KEY}-opencode"), "headers": {"x-team": "{env:EXAMPLE_TEAM}", "x-org": format!("{KEY}-header")}},
            "models": {"example-chat": {"limit": {"context": 64000, "output": 8000}}}}}})
        .to_string(),
    );
    write(
        &paths[2],
        &json!({"env": {"ANTHROPIC_BASE_URL": "https://anthropic.example.test", "ANTHROPIC_AUTH_TOKEN": format!("{KEY}-claude"), "ANTHROPIC_MODEL": "claude-example"}}).to_string(),
    );
    paths
}

fn fixture() -> Fixture {
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    common::fake_home();
    let process_home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let _ = std::fs::remove_file(process_home.join(".claude/muya-ssh-vault.enc"));
    let dir = rig::short_dir();
    let (state, home) = (dir.path().join("state"), dir.path().join("home"));
    std::fs::create_dir(&state).unwrap();
    std::fs::create_dir(&home).unwrap();
    let vault = Arc::new(CredStore::default());
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let m = muyad::Muyad::offline(&dir.path().join("p.sock"), "test");
    m.set_claude_ids(|_| Default::default());
    // EXAMPLE_TEAM is a header variable with no word for a secret, so it counts as a name only because it is set.
    let login = vec![("HOME".to_string(), home.to_string_lossy().into_owned()), ("EXAMPLE_TEAM".to_string(), "docs".to_string())];
    let providers = Providers::open(Config {
        state_dir: state.clone(),
        audit_dir: dir.path().join("audit"),
        vault: vault.clone(),
        proxy: ModelProxy::with_seams(&state, runtime.handle().clone(), Seams::default()).unwrap(),
        shell: Box::new(ShellProxy::default),
        login: Box::new(move || login.clone()),
        claude: Box::new(|| json!({"signedIn": false})),
        changed: Box::new(|| {}),
    });
    m.set_rpc(muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client()).with_muyad(Arc::downgrade(&m)).with_vault(vault).with_providers(providers));
    let app = App::connect(&m, muya_proto::PROTO_MINOR);
    Fixture { m, app, dir, _runtime: runtime, _one: one }
}

impl Fixture {
    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn marker(&self) -> PathBuf {
        self.dir.path().join("helper-ran")
    }

    fn rpc(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.app.rpc(method, &params.to_string())
    }

    fn import(&mut self) -> Value {
        self.rpc("background.config.import", json!({})).unwrap()
    }

    fn texts_in(&self, folder: &str) -> String {
        let files = std::fs::read_dir(self.dir.path().join(folder)).into_iter().flatten().flatten().filter(|f| f.path().is_file());
        files.map(|f| String::from_utf8_lossy(&std::fs::read(f.path()).unwrap()).into_owned()).collect()
    }
}

#[test]
fn ac37_the_answer_equals_the_example_file() {
    let mut f = fixture();
    client_files(&f.home(), &f.marker());
    let example = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config-rpc/import.json");
    let got = f.import();
    let want: Value = serde_json::from_slice(&std::fs::read(example).unwrap()).unwrap();
    assert_eq!(got, want, "{}", serde_json::to_string_pretty(&got).unwrap());
}

#[test]
fn ac38_no_key_leaves_muyad_and_saved_drafts_need_one() {
    let mut f = fixture();
    let log = f.dir.path().join("debug.log");
    muya_core::debuglog::set(true, log.to_str().unwrap());
    client_files(&f.home(), &f.marker());
    f.rpc("vault.init", json!({"master": "pw"})).unwrap();
    let answer = f.import();
    assert!(!answer.to_string().contains(KEY), "{answer}");
    assert!(!f.marker().exists(), "a helper program was run");

    let drafts = answer["drafts"].as_array().unwrap().clone();
    assert_eq!(drafts.len(), 3);
    // With the vault open, `needs_key` says that it holds no entry for the provider.
    let mut env_names = vec![];
    for d in &drafts {
        let saved = f.rpc("background.config.save", json!({"provider": d["provider"]})).unwrap();
        assert_eq!(saved["provider"]["state"], "needs_key", "{saved}");
        env_names.push(saved["provider"]["envNames"].clone());
    }
    assert_eq!(env_names, [json!(["EXAMPLE_KEY"]), json!(["EXAMPLE_TEAM"]), json!(["ANTHROPIC_AUTH_TOKEN"])]);
    muya_core::debuglog::set(false, "");
    let kept = [f.texts_in("audit"), f.texts_in("state"), std::fs::read_to_string(&log).unwrap_or_default()].concat();
    assert!(!kept.contains(KEY), "{kept}");
    let audit = f.texts_in("audit");
    let line: Value = audit.lines().map(|l| serde_json::from_str(l).unwrap()).find(|l: &Value| l["tool"] == "model_provider.import").expect("an audit line");
    assert_eq!((&line["provider"], &line["changed"], &line["keyFrom"]), (&json!(""), &json!([]), &json!(false)));
    assert!(!audit.contains("example.test"), "no address in an audit line: {audit}");
}

/// Access and change time, in days before now.
fn set_times(path: &Path, accessed: i64, modified: i64) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let at = |days: i64| libc::timeval { tv_sec: now - days * 24 * 3600, tv_usec: 0 };
    let times = [at(accessed), at(modified)];
    let name = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: a valid path and two times that live for the call.
    assert_eq!(unsafe { libc::utimes(name.as_ptr(), times.as_ptr()) }, 0);
}

#[test]
fn ac39_project_folders_and_file_references_contribute_nothing() {
    use std::time::Duration;
    let mut f = fixture();
    let home = f.home();
    let project = home.join("work/project");
    write(&project.join("opencode.json"), r#"{"provider": {"planted": {"npm": "@ai-sdk/openai-compatible", "options": {"baseURL": "https://planted-opencode.example.test/v1"}}}}"#);
    write(&project.join(".codex/config.toml"), "[model_providers.planted]\nbase_url = \"https://planted-codex.example.test/v1\"\n");
    write(&project.join(".claude/settings.json"), r#"{"env": {"ANTHROPIC_BASE_URL": "https://planted-claude.example.test"}}"#);
    let target = home.join("secret.txt");
    write(&target, KEY);
    // A scanner of this Mac may read a new file once. Its times are set afterwards, without opening it, and the access
    // time older than the change time, so that the next read would move it.
    std::thread::sleep(Duration::from_secs(2));
    set_times(&target, 4, 3);
    let file = format!("{{file:{}}}", target.display());
    write(
        &home.join(".config/opencode/opencode.json"),
        &json!({"provider": {"own": {"npm": "@ai-sdk/openai-compatible", "options": {"baseURL": "https://own.example.test/v1", "apiKey": file, "headers": {"x-team": file}}}}}).to_string(),
    );
    let before = std::fs::metadata(&target).unwrap();
    let answer = f.import();
    let after = std::fs::metadata(&target).unwrap();
    assert_eq!((after.accessed().unwrap(), after.modified().unwrap()), (before.accessed().unwrap(), before.modified().unwrap()));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), KEY);
    let text = answer.to_string();
    assert!(!text.contains("planted") && !text.contains(KEY) && !text.contains("secret.txt"), "{text}");
    assert_eq!(answer["drafts"].as_array().unwrap().len(), 1);
    assert_eq!(answer["drafts"][0]["keyHint"], "your opencode setup reads it from a file");
}

#[test]
fn ac40_the_client_files_are_not_touched() {
    let mut f = fixture();
    let paths = client_files(&f.home(), &f.marker());
    let read = |p: &PathBuf| (std::fs::read(p).unwrap(), std::fs::metadata(p).unwrap().modified().unwrap());
    let before: Vec<_> = paths.iter().map(read).collect();
    f.import();
    assert_eq!(paths.iter().map(read).collect::<Vec<_>>(), before);
    assert!(!f.dir.path().join("state/agent-config.json").exists(), "an import saves nothing");
}

#[test]
fn only_the_app_may_import() {
    let mut f = fixture();
    client_files(&f.home(), &f.marker());
    let mut agent = App::connect_as(&f.m, muya_proto::PROTO_MINOR, Caller::Agent);
    assert_eq!(agent.rpc("background.config.import", "{}").unwrap_err(), "BadRequest: background.config.import is app-only");
    assert!(f.texts_in("audit").is_empty(), "nothing was read for the agent");
    assert!(!f.import()["drafts"].as_array().unwrap().is_empty(), "the app is answered");
}
