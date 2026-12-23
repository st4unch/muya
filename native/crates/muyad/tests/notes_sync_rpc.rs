//! `notes_sync.*` over the daemon's Rpc socket: operator only, validated, and quiet while sync is off.
//! `cargo test -p muyad --test notes_sync_rpc`.

mod common;

use common::App;
use muya_core::bridge_remote::SyncMember;
use muyad::rpc_bridge::Caller;
use muyad::sync_host::{DirPeer, Directory, Env, SyncHost, Timing};
use muyad::sync_net::BoxFuture;
use serde_json::json;
use std::sync::Arc;

struct NoPeers;

impl Directory for NoPeers {
    fn seed(&self) -> BoxFuture<'_, Result<zeroize::Zeroizing<[u8; 32]>, String>> {
        Box::pin(async { Ok(zeroize::Zeroizing::new([9; 32])) })
    }
    fn members(&self) -> BoxFuture<'_, Vec<SyncMember>> {
        Box::pin(async { Vec::new() })
    }
    fn peers(&self) -> BoxFuture<'_, Vec<DirPeer>> {
        Box::pin(async { Vec::new() })
    }
    fn set_vault_sync(&self, _: &str, _: bool) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Err("unknown peer".into()) })
    }
}

struct Fixture {
    m: Arc<muyad::Muyad>,
    state: tempfile::TempDir,
    _audit: tempfile::TempDir,
}

/// A daemon with the real Rpc and a sync host on throwaway directories (never the real `HOME`).
fn fixture() -> Fixture {
    common::fake_home();
    let (state, audit) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let host = SyncHost::start(Env {
        sync_dir: state.path().to_path_buf(),
        audit_dir: audit.path().to_path_buf(),
        directory: Arc::new(NoPeers),
        vault_path: Arc::new(|| None),
        emit: Arc::new(|| {}),
        timing: Timing::default(),
        bind: Some("127.0.0.1:0".parse().unwrap()),
        mdns: None,
    })
    .unwrap();
    let m = muyad::Muyad::offline(&std::env::temp_dir().join(format!("mns-{}.sock", std::process::id())), "test");
    m.set_claude_ids(|_| Default::default());
    m.set_rpc(muyad::rpc::Rpc::new(muya_core::schedules::ScheduleState::client()).with_muyad(Arc::downgrade(&m)).with_sync(host));
    Fixture { m, state, _audit: audit }
}

const METHODS: [(&str, &str); 8] = [
    ("notes_sync.status", "{}"),
    ("notes_sync.set_config", r#"{"enabled":false}"#),
    ("notes_sync.devices", "{}"),
    ("notes_sync.set_device", r#"{"spki_hash":"x","sync":false}"#),
    ("notes_sync.sync_now", "{}"),
    ("notes_sync.conflicts", "{}"),
    ("notes_sync.confirm_deletes", r#"{"spki_hash":"x","count":3}"#),
    ("notes_sync.app_active", "{}"),
];

#[test]
fn agent_caller_is_refused_on_every_method() {
    let f = fixture();
    let mut agent = App::connect_as(&f.m, muya_proto::PROTO_MINOR, Caller::Agent);
    for (method, params) in METHODS {
        assert_eq!(agent.rpc(method, params).unwrap_err(), format!("BadRequest: {method} is app-only"), "{method}");
    }
    assert!(!f.state.path().join("config.json").exists(), "a refused call changed nothing");
}

#[test]
fn the_operator_reaches_every_method() {
    let f = fixture();
    let mut app = App::connect(&f.m, muya_proto::PROTO_MINOR);
    for (method, params) in METHODS {
        // Some of these fail on purpose (no such device); none may be "unknown method" or "app-only".
        if let Err(e) = app.rpc(method, params) {
            assert!(!e.contains("unknown method") && !e.contains("app-only"), "{method}: {e}");
        }
    }
}

#[test]
fn status_when_off() {
    let f = fixture();
    let mut app = App::connect(&f.m, muya_proto::PROTO_MINOR);
    let s = app.rpc("notes_sync.status", "{}").unwrap();
    assert_eq!((s["enabled"].clone(), s["state"].clone(), s["local_addrs"].clone(), s["devices"].clone()), (json!(false), json!("Off"), json!([]), json!([])), "{s}");
    assert_eq!(s["network"], json!(null));
    assert!(s.get("vault_path").is_some_and(serde_json::Value::is_null), "the bound folder is part of the status: {s}");
    assert_eq!(app.rpc("notes_sync.devices", "{}").unwrap(), json!([]));
    assert_eq!(app.rpc("notes_sync.conflicts", "{}").unwrap(), json!([]));
}

#[test]
fn set_config_rejects_enable_without_network() {
    let f = fixture();
    let mut app = App::connect(&f.m, muya_proto::PROTO_MINOR);
    let e = app.rpc("notes_sync.set_config", r#"{"enabled":true}"#).unwrap_err();
    assert!(e.contains("network"), "{e}");
    assert!(app.rpc("notes_sync.set_config", r#"{"enabled":true,"mode":{"Interval":7},"network":"Local"}"#).unwrap_err().contains("interval"));
    assert!(!f.state.path().join("config.json").exists(), "nothing was saved");
    assert_eq!(app.rpc("notes_sync.status", "{}").unwrap()["enabled"], json!(false));
}

#[test]
fn set_config_takes_only_known_fields_and_keeps_the_rest() {
    let f = fixture();
    let mut app = App::connect(&f.m, muya_proto::PROTO_MINOR);
    let e = app.rpc("notes_sync.set_config", r#"{"vault_path":"/tmp/elsewhere"}"#).unwrap_err();
    assert!(e.contains("vault_path"), "the vault binding is not the app's to set: {e}");
    app.rpc("notes_sync.set_config", r#"{"mode":"Manual","retention_days":90,"device_label":"Desk"}"#).unwrap();
    app.rpc("notes_sync.set_config", r#"{"network":"Local"}"#).unwrap();
    let s = app.rpc("notes_sync.status", "{}").unwrap();
    assert_eq!((s["mode"].clone(), s["network"].clone(), s["device_label"].clone(), s["enabled"].clone()), (json!("Manual"), json!("Local"), json!("Desk"), json!(false)), "{s}");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(f.state.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(saved["retention_days"], json!(90), "{saved}");
    app.rpc("notes_sync.set_config", r#"{"retention_days":null}"#).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(f.state.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(saved["retention_days"], json!(null), "an explicit null means keep forever: {saved}");
    assert!(app.rpc("notes_sync.set_config", r#"{"device_label":""}"#).is_err());
    assert!(app.rpc("notes_sync.set_device", r#"{"spki_hash":"x"}"#).unwrap_err().contains("sync"), "missing field is a bad request");
}

#[test]
fn lan_discovery_is_a_known_bool_field_and_off_by_default() {
    let f = fixture();
    let mut app = App::connect(&f.m, muya_proto::PROTO_MINOR);
    let s = app.rpc("notes_sync.status", "{}").unwrap();
    assert_eq!((&s["lan_discovery"], &s["lan_discovery_running"]), (&json!(false), &json!(false)), "{s}");
    assert!(app.rpc("notes_sync.set_config", r#"{"lan_discovery":"yes"}"#).unwrap_err().contains("lan_discovery"));
    app.rpc("notes_sync.set_config", r#"{"lan_discovery":true}"#).unwrap();
    let s = app.rpc("notes_sync.status", "{}").unwrap();
    assert_eq!((&s["lan_discovery"], &s["lan_discovery_running"]), (&json!(true), &json!(false)), "configured on, sync off: not running: {s}");
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(f.state.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(saved["lan_discovery"], json!(true), "{saved}");
}

#[test]
fn confirm_deletes_needs_the_count_that_was_shown() {
    let f = fixture();
    let mut app = App::connect(&f.m, muya_proto::PROTO_MINOR);
    let e = app.rpc("notes_sync.confirm_deletes", r#"{"spki_hash":"x"}"#).unwrap_err();
    assert!(e.contains("count"), "a confirmation without the shown count is a bad request: {e}");
    let e = app.rpc("notes_sync.confirm_deletes", r#"{"spki_hash":"x","count":-1}"#).unwrap_err();
    assert!(e.contains("bad parameters"), "{e}");
}
