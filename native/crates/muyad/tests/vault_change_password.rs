//! Changing the master password through a real `muyad` (docs/prd-vault-change-password.md §3) under a throwaway `HOME`. The
//! steps are stopped with files next to the vault (`muya_core::credstore`, test-hooks). `cargo build --workspace` first, then
//! `cargo test -p muyad --features test-hooks --test vault_change_password`.
#![cfg(feature = "test-hooks")]

#[path = "common/model_daemon.rs"]
mod daemon;
#[path = "common/model_rig.rs"]
mod rig;

use daemon::{Daemon, Options};
use muya_proto::{Control, Decoder, Frame, Role};
use rig::{wait_until, Provider, KEY, MODEL, SOON};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const OLD: &str = "SENTINEL old password 5530";
const NEW: &str = "SENTINEL new password 8126";
const EARLIER: &str = "earlierPassword";
/// A change in a debug build, on a busy Mac.
const LONG: Duration = Duration::from_secs(60);

struct Fx {
    d: Daemon,
}

/// One call as the app on a connection of its own, for a thread.
fn call(socket: PathBuf, role: Role, method: &str, params: String) -> Result<Value, String> {
    let mut s = UnixStream::connect(socket).unwrap();
    s.set_read_timeout(Some(LONG)).unwrap();
    s.write_all(&Frame::Control(muya_proto::hello(role, "vault-test")).encode()).unwrap();
    s.write_all(&Frame::Control(Control::Rpc { req: 1, method: method.into(), params }).encode()).unwrap();
    let mut dec = Decoder::default();
    loop {
        while let Some(f) = dec.next_frame().unwrap() {
            match f {
                Frame::Control(Control::RpcReply { ok: true, result, .. }) => return Ok(serde_json::from_str(&result).unwrap()),
                Frame::Control(Control::RpcReply { result, .. }) => return Err(result),
                Frame::Control(Control::Error { message, .. }) => return Err(message),
                _ => {}
            }
        }
        let mut buf = [0u8; 65536];
        match s.read(&mut buf) {
            Ok(n) if n > 0 => dec.push(&buf[..n]),
            _ => return Err("closed".into()),
        }
    }
}

type Running = std::thread::JoinHandle<Result<Value, String>>;

impl Fx {
    /// An open store with one entry, `web`.
    fn new() -> Self {
        let f = Self { d: Daemon::start(Options::default()) };
        f.rpc("vault.init", json!({ "master": OLD })).unwrap();
        f.add("web");
        std::fs::create_dir(f.hooks()).unwrap();
        f
    }
    fn rpc(&self, method: &str, params: Value) -> Result<Value, String> {
        call(self.d.path("m.sock"), Role::App, method, params.to_string())
    }
    fn vault(&self) -> PathBuf {
        self.d.home().join(".claude/muya-ssh-vault.enc")
    }
    fn hooks(&self) -> PathBuf {
        self.vault().with_file_name("MUYA_TEST_VAULT")
    }
    fn on(&self, name: &str) {
        std::fs::write(self.hooks().join(name), "").unwrap();
    }
    fn off(&self, name: &str) {
        std::fs::remove_file(self.hooks().join(name)).unwrap();
    }
    fn add(&self, label: &str) {
        self.rpc("vault.add", json!({ "label": label, "secretKind": "password", "secret": "s3cret" })).unwrap();
    }
    fn change(&self) -> Result<Value, String> {
        self.rpc("vault.change_password", json!({ "current": OLD, "new": NEW }))
    }
    /// A change on its own connection, stopped at `point`.
    fn change_until(&self, point: &str) -> Running {
        self.on(&format!("pause-{point}"));
        let socket = self.d.path("m.sock");
        let running = std::thread::spawn(move || call(socket, Role::App, "vault.change_password", json!({ "current": OLD, "new": NEW }).to_string()));
        wait_until(point, LONG, || self.hooks().join(format!("reached-{point}")).exists());
        running
    }
    fn status(&self) -> Value {
        self.rpc("vault.status", json!({})).unwrap()
    }
    fn bytes(&self) -> Vec<u8> {
        std::fs::read(self.vault()).unwrap()
    }
    fn labels(&self) -> Vec<String> {
        let list = self.rpc("vault.list", json!({})).unwrap();
        list.as_array().unwrap().iter().map(|e| e["label"].as_str().unwrap().into()).collect()
    }
    fn unlock(&self, master: &str) -> Result<Value, String> {
        self.rpc("vault.unlock", json!({ "master": master }))
    }
    fn lock(&self) {
        self.rpc("vault.lock", json!({})).unwrap();
    }
    /// Locks, then checks that only `password` opens the store, with these entries. Leaves it open.
    fn opens_only_with(&self, password: &str, other: &str, labels: &[&str]) {
        self.lock();
        assert_eq!(self.unlock(other).unwrap_err(), "Wrong master password.");
        self.unlock(password).unwrap();
        assert_eq!(self.labels(), labels);
    }
    fn broker(&self, request: Value) -> Value {
        let mut s = UnixStream::connect(self.d.path("b.sock")).unwrap();
        s.set_read_timeout(Some(LONG)).unwrap();
        writeln!(s, "{request}").unwrap();
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
    /// An agent's program gets the value from the store at that moment.
    fn agent_reads_the_secret(&self) {
        let r = self.broker(json!({ "op": "run_with_secrets", "caller": "e2e", "cwd": "/tmp", "argv": ["/usr/bin/wc", "-c"], "stdin": "{{muya-secret:web}}" }));
        assert!(r["ok"] == true && r["stdout"].as_str().unwrap().trim() == "6", "{r}");
    }
    /// Every event an attached app gets from now on.
    fn events(&self) -> Arc<Mutex<Vec<String>>> {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut s = UnixStream::connect(self.d.path("m.sock")).unwrap();
        s.write_all(&Frame::Control(muya_proto::hello(Role::App, "events")).encode()).unwrap();
        let (into, ready) = (seen.clone(), std::sync::mpsc::channel());
        std::thread::spawn(move || {
            let (mut dec, mut buf) = (Decoder::default(), [0u8; 65536]);
            while let Ok(n @ 1..) = s.read(&mut buf) {
                dec.push(&buf[..n]);
                while let Ok(Some(Frame::Control(c))) = dec.next_frame() {
                    match c {
                        Control::Welcome { .. } => ready.0.send(()).unwrap(),
                        Control::Event { name, payload } => into.lock().unwrap().push(format!("{name} {payload}")),
                        _ => {}
                    }
                }
            }
        });
        ready.1.recv_timeout(SOON).unwrap();
        seen
    }
}

fn files_of(dir: &std::path::Path, all: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() => files_of(&e.path(), all),
            Ok(t) if t.is_file() => all.push(e.path()),
            _ => {}
        }
    }
}

// AC2
#[test]
fn a_change_on_an_unlocked_store_is_invisible_to_agents_and_later_saves_use_the_new_key() {
    let f = Fx::new();
    let provider = Provider::start(f.d.dir.path(), "model", None);
    let id = f.d.provider("Kept", &format!("http://127.0.0.1:{}/v1", provider.port), json!({}), json!({ "key": KEY, "keepWhileLocked": true }));
    let model = json!({ "model": format!("{id}/{MODEL}") });
    let definition = json!({ "name": "loc", "kind": "stdio", "command": env!("CARGO_BIN_EXE_mcp-gateway-fixture"), "args": [],
        "envRefs": [{ "name": "FIXTURE_VALUE", "vaultRef": "web" }], "sandbox": { "enabled": true, "paths": [] } });
    let preview = f.rpc("gateway.server_preview", json!({ "definition": definition })).unwrap();
    f.rpc("gateway.server_save", json!({ "definition": definition, "consentHash": preview["definitionHash"] })).unwrap();
    let served = |name: &str| {
        f.agent_reads_the_secret();
        let sent = provider.of("request").len();
        f.d.run_agent(name, "hello", model.clone());
        assert_eq!(provider.of("request").len(), sent + 1, "{name}: the provider got its key");
        let test = f.rpc("gateway.tool_test", json!({ "name": "loc", "tool": "inspect_fixture", "arguments": { "action": "inspect" } })).unwrap();
        assert_eq!(test["result"]["structuredContent"]["valuePresent"], true, "{name}: {test}");
        assert_eq!(f.d.status()["heldKeys"], 1, "{name}");
    };
    served("before");
    let events = f.events();
    let running = f.change_until("P1");
    served("at P1");
    f.off("pause-P1");
    let reply = running.join().unwrap().unwrap();
    assert_eq!(reply, json!({ "changed": true, "unlocked": true, "touchId": null, "notes": [] }));
    assert_eq!(f.status()["unlocked"], true);
    served("after");
    f.add("later");
    let seen = events.lock().unwrap().clone();
    assert!(!seen.is_empty() && !seen.iter().any(|e| e.contains("vault")), "{seen:?}");
    f.opens_only_with(NEW, OLD, &["web", "later"]);
    wait_until("the lock event of this test's own lock", SOON, || events.lock().unwrap().iter().any(|e| e.starts_with("muya://vault-locked")));
}

// AC3
#[test]
fn a_change_on_a_locked_store_leaves_it_locked() {
    let f = Fx::new();
    std::fs::create_dir(f.hooks().join("keychain")).unwrap();
    f.rpc("vault.touchid.enable", json!({})).unwrap();
    // An unlock hook would hold this provider's key.
    let provider = Provider::start(f.d.dir.path(), "model", None);
    f.d.provider("Kept", &format!("http://127.0.0.1:{}/v1", provider.port), json!({}), json!({ "key": KEY, "keepWhileLocked": true }));
    f.lock();
    assert_eq!(f.d.status()["heldKeys"], 0);
    let events = f.events();
    let reply = f.change().unwrap();
    assert_eq!(reply, json!({ "changed": true, "unlocked": false, "touchId": { "enabled": true }, "notes": [] }));
    let status = f.status();
    assert_eq!((&status["unlocked"], &status["biometricAvailable"]), (&json!(false), &json!(true)));
    assert_eq!(f.d.status()["heldKeys"], 0, "no unlock hook ran");
    assert!(events.lock().unwrap().is_empty(), "{events:?}");
    f.rpc("vault.unlock", json!({ "biometric": true })).unwrap();
    assert_eq!(f.labels(), ["web"]);
    f.opens_only_with(NEW, OLD, &["web"]);
}

// AC4, the texts of the daemon.
#[test]
fn the_refusals_have_their_fixed_texts() {
    let f = Fx::new();
    let before = f.bytes();
    let change = |current: &str, new: &str| f.rpc("vault.change_password", json!({ "current": current, "new": new })).unwrap_err();
    for _ in 0..3 {
        assert_eq!(change("nope", NEW), "Wrong master password.");
    }
    assert_eq!(change(OLD, " \t"), "Choose a new master password.");
    assert_eq!(change(OLD, OLD), "The new password is the same as the current one.");
    assert_eq!(f.bytes(), before);
    f.change().unwrap();
    std::fs::write(f.vault(), "not a vault").unwrap();
    assert_eq!(change(NEW, OLD), "The password store file is damaged or is not a Muya vault.");
    assert_eq!(f.bytes(), b"not a vault");
    std::fs::remove_file(f.vault()).unwrap();
    assert!(change(NEW, OLD).starts_with("There is no password store on this Mac yet"));
    assert!(!f.vault().exists());
}

// AC5, together with `an_agent_caller_is_refused_every_vault_read_write_export_and_import` in rpc.rs.
#[test]
fn the_broker_and_muyactl_cannot_change_the_master_password() {
    let f = Fx::new();
    let before = f.bytes();
    let params = json!({ "current": OLD, "new": NEW });
    for op in ["vault.change_password", "vault_change_password", "change_password", "changePassword", "change_master_password", "credstore_rekey", "Vault.Change_Password"] {
        for request in [json!({ "op": op, "caller": "e2e", "current": OLD, "new": NEW }), json!({ "op": op, "arguments": params }), json!({ "op": op, "params": params })] {
            let answer = f.broker(request);
            assert_eq!((&answer["ok"], &answer["error"]), (&json!(false), &json!(format!("unknown op '{op}'"))), "{answer}");
        }
    }
    assert_eq!(call(f.d.path("m.sock"), Role::Muyactl, "vault.change_password", params.to_string()).unwrap_err(), "muyactl is read-only");
    assert_eq!(f.bytes(), before);
    f.opens_only_with(OLD, NEW, &["web"]);
}

// AC8, as the app sees it.
#[test]
fn a_save_after_a_change_elsewhere_is_refused_without_an_event() {
    let f = Fx::new();
    let old = f.bytes();
    f.change().unwrap();
    // The file of another password generation than the one in memory.
    std::fs::write(f.vault(), &old).unwrap();
    let events = f.events();
    let e = f.rpc("vault.add", json!({ "label": "mine", "secretKind": "token", "secret": "v" })).unwrap_err();
    assert_eq!(e, "The Password Store file was changed by another copy of Muya on this Mac. Your last edit was not saved. Copy anything you still need, then lock the store and unlock it again.");
    let changed = f.rpc("vault.change_password", json!({ "current": NEW, "new": "x" })).unwrap_err();
    assert!(changed.starts_with("The store file and the open store differ"), "{changed}");
    assert_eq!((f.labels(), f.status()["unlocked"].clone(), f.bytes()), (vec!["web".to_string()], json!(true), old));
    assert!(events.lock().unwrap().is_empty(), "{events:?}");
}

// AC14
#[test]
fn killing_or_upgrading_muyad_mid_change_never_leaves_a_mix() {
    for (point, valid, other) in [("P2", OLD, NEW), ("P3", NEW, OLD)] {
        let mut f = Fx::new();
        let running = f.change_until(point);
        f.d.kill();
        assert_eq!(running.join().unwrap().unwrap_err(), "closed");
        f.off(&format!("pause-{point}"));
        f.d.run();
        assert_eq!(f.unlock(other).unwrap_err(), "Wrong master password.", "{point}");
        assert_eq!(f.unlock(valid).unwrap()[EARLIER], false, "{point}");
        assert_eq!((f.labels(), f.status()[EARLIER].clone()), (vec!["web".into()], json!(false)), "{point}");
        // The leftover of the killed one is in nobody's way.
        f.add("after");
        assert_eq!(f.labels(), ["web", "after"]);
    }

    let mut f = Fx::new();
    let before = f.bytes();
    let running = f.change_until("P2");
    f.rpc("upgrade.begin", json!({})).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert!(UnixStream::connect(f.d.path("m.sock")).is_ok() && f.bytes() == before, "it still waits for the commit");
    f.off("pause-P2");
    let _ = running.join().unwrap();
    wait_until("the planned exit", SOON, || UnixStream::connect(f.d.path("m.sock")).is_err());
    assert!(f.bytes() != before, "the commit came first");
    f.d.kill();
    f.d.run();
    f.unlock(NEW).unwrap();
    assert_eq!(f.labels(), ["web"]);
}

/// "Restart sessions now", launchd's signal, and a terminal service that ends: none of them cuts a change off.
#[test]
fn every_exit_of_muyad_waits_for_the_commit_of_a_change() {
    for exit in ["restart sessions", "SIGTERM", "ptyd ended"] {
        let mut f = Fx::new();
        let before = f.bytes();
        let running = f.change_until("P2");
        match exit {
            "restart sessions" => {
                let mut s = UnixStream::connect(f.d.path("m.sock")).unwrap();
                s.write_all(&Frame::Control(muya_proto::hello(Role::App, "vault-test")).encode()).unwrap();
                s.write_all(&Frame::Control(Control::Upgrade).encode()).unwrap();
                std::thread::sleep(Duration::from_secs(1));
            }
            "SIGTERM" => assert_eq!(unsafe { libc::kill(f.d.pid(), libc::SIGTERM) }, 0),
            _ => f.d.end_ptyd(),
        }
        std::thread::sleep(Duration::from_secs(1));
        assert!(UnixStream::connect(f.d.path("m.sock")).is_ok() && f.bytes() == before, "{exit}: it still waits for the commit");
        f.off("pause-P2");
        let _ = running.join().unwrap();
        wait_until("the exit", SOON, || UnixStream::connect(f.d.path("m.sock")).is_err());
        assert!(f.bytes() != before, "{exit}: the commit came first");
        f.d.kill();
        f.d.start_ptyd();
        f.d.run();
        f.unlock(NEW).unwrap();
        assert_eq!(f.labels(), ["web"], "{exit}");
    }
}

/// For an app that lost the answer: it can still tell this change from one of another copy of Muya.
#[test]
fn status_keeps_the_answer_of_the_last_change_with_its_salt() {
    let f = Fx::new();
    assert!(f.status()["lastChange"].is_null());
    f.on("fail-folder-sync");
    let mut answer = f.change().unwrap();
    f.off("fail-folder-sync");
    let status = f.status();
    answer["saltDigest"] = status["saltDigest"].clone();
    assert_eq!((&status["lastChange"], answer["notes"].as_array().unwrap().len()), (&answer, 1));
    // A refused change leaves it.
    f.change().unwrap_err();
    assert_eq!(f.status()["lastChange"], answer);
}

#[test]
fn no_vault_call_quotes_a_parameter_it_did_not_understand() {
    let f = Fx::new();
    let secret = json!("SENTINEL s3cret");
    for (method, params) in [
        ("vault.unlock", json!({ "master": OLD, "enableTouchId": secret })),
        ("vault.unlock", secret.clone()),
        ("vault.init", secret.clone()),
        ("vault.init", json!([[secret]])),
        ("vault.add", json!({ "label": "l", "secretKind": "token", "secret": "s", "group": { "SENTINEL": 1 } })),
        ("vault.add", secret.clone()),
        ("vault.save", json!([{ "x": secret }])),
        ("vault.save", secret.clone()),
        ("vault.update", secret.clone()),
        ("vault.export_master", secret.clone()),
        ("vault.export_cred", secret.clone()),
        ("vault.import_secret", secret.clone()),
        ("vault.import_key", secret.clone()),
        ("vault.reveal", secret.clone()),
        ("vault.remove", secret.clone()),
        ("vault.export_backup", secret.clone()),
    ] {
        assert_eq!(f.rpc(method, params).unwrap_err(), "The request was not understood.", "{method}");
    }
    assert_eq!(f.labels(), ["web"]);
    f.lock();
    assert_eq!(call(f.d.path("m.sock"), Role::App, "vault.unlock", String::new()).unwrap_err(), "Type the master password.");
}

// AC16
#[test]
fn a_stale_touch_id_key_is_explained() {
    const STALE: &str = "The Touch ID key no longer matches the store (the master password changed). Unlock with the master password and turn Touch ID on again.";
    let f = Fx::new();
    let old_file = f.bytes();
    let item = f.hooks().join("keychain/item");
    std::fs::create_dir(f.hooks().join("keychain")).unwrap();
    f.rpc("vault.touchid.enable", json!({})).unwrap();
    let old_key = std::fs::read(&item).unwrap();
    f.change().unwrap();
    let new_key = std::fs::read(&item).unwrap();
    assert_ne!(old_key, new_key);
    f.lock();
    let touch_id = || f.rpc("vault.unlock", json!({ "biometric": true }));

    // An older copy brought the file back: the key is right for the store that belongs here, so it stays.
    let new_file = f.bytes();
    std::fs::write(f.vault(), &old_file).unwrap();
    assert_eq!(touch_id().unwrap_err(), STALE);
    assert!(item.exists() && f.status()["biometricAvailable"] == true);
    std::fs::write(f.vault(), &new_file).unwrap();
    touch_id().unwrap();
    f.lock();

    std::fs::write(&item, &old_key).unwrap();
    assert_eq!(touch_id().unwrap_err(), STALE);
    let prefs: Value = serde_json::from_slice(&std::fs::read(f.vault().with_file_name("muya-vault-prefs.json")).unwrap()).unwrap();
    assert!(!item.exists() && prefs["biometricUnlockEnabled"] == false && f.status()["unlocked"] == false);
}

// AC17
#[test]
fn an_earlier_password_is_named_only_when_the_salt_proves_it() {
    let f = Fx::new();
    let (first, first_salt) = (f.bytes(), f.status()["saltDigest"].clone());
    assert_eq!(f.status()[EARLIER], false, "no marker");
    f.change().unwrap();
    let second = f.bytes();
    assert!(f.status()["saltDigest"] != first_salt && f.status()[EARLIER] == false);
    f.rpc("vault.change_password", json!({ "current": NEW, "new": "third" })).unwrap();
    for (file, password) in [(&first, OLD), (&second, NEW)] {
        f.lock();
        std::fs::write(f.vault(), file).unwrap();
        assert_eq!(f.unlock(password).unwrap()[EARLIER], true);
        assert_eq!(f.status()[EARLIER], true);
    }
    // Until the next change.
    f.rpc("vault.change_password", json!({ "current": NEW, "new": "fourth" })).unwrap();
    assert_eq!(f.status()[EARLIER], false);
    // A store of its own is not one of ours, and without the marker nothing is said.
    f.lock();
    std::fs::write(f.vault(), &first).unwrap();
    std::fs::remove_file(f.vault().with_file_name("muya-ssh-vault.superseded.json")).unwrap();
    assert_eq!((f.unlock(OLD).unwrap()[EARLIER].clone(), f.status()[EARLIER].clone()), (json!(false), json!(false)));
}

// AC18
#[test]
fn no_text_or_log_line_carries_either_password() {
    let f = Fx::new();
    let log = f.d.home().join("debug.log");
    f.rpc("debug_log.set", json!({ "enabled": true, "path": log })).unwrap();
    let events = f.events();
    let mut texts = Vec::new();
    let raw = |params: String| call(f.d.path("m.sock"), Role::App, "vault.change_password", params);
    for malformed in [
        json!([OLD]).to_string(),
        json!(OLD).to_string(),
        json!({ "current": { OLD: NEW }, "new": NEW }).to_string(),
        json!({ "current": OLD }).to_string(),
        json!({ OLD: NEW, "current": 5, "new": NEW }).to_string(),
        format!("{{\"current\": \"{OLD}\", {NEW}"),
        String::new(),
    ] {
        assert_eq!(raw(malformed).unwrap_err(), "The request was not understood.");
    }
    texts.push(raw(json!({ "current": NEW, "new": OLD }).to_string()).unwrap_err());
    texts.push(raw(json!({ "current": OLD, "new": OLD }).to_string()).unwrap_err());
    for step in ["fail-write", "fail-read-back", "fail-rename", "fail-lock-broken"] {
        f.on(step);
        texts.push(f.change().unwrap_err());
        f.off(step);
    }
    for note in ["fail-folder-sync", "fail-marker", "fail-lock-unsupported"] {
        f.on(note);
    }
    let reply = f.change().unwrap();
    assert_eq!(reply["notes"].as_array().unwrap().len(), 3, "{reply}");
    // An ordinary save has only the debug log for its note.
    f.add("logged");
    texts.push(reply.to_string());
    texts.push(f.status().to_string());
    texts.extend(events.lock().unwrap().iter().cloned());
    for t in &texts {
        assert!(!t.contains("SENTINEL"), "{t}");
    }
    let mut files = Vec::new();
    files_of(f.d.dir.path(), &mut files);
    assert!(files.contains(&log) && files.contains(&f.vault()), "the debug log and the vault are looked at");
    for file in files {
        let bytes = std::fs::read(&file).unwrap_or_default();
        for password in [OLD, NEW] {
            // The vault too: it is sealed.
            assert!(!bytes.windows(password.len()).any(|w| w == password.as_bytes()), "{}", file.display());
        }
    }
}

// AC19, the daemon's half.
#[test]
fn status_says_changing_from_start_to_every_exit_including_a_panic() {
    let f = Fx::new();
    let changing = || f.status()["changing"].clone();
    assert_eq!(changing(), false);
    let digest = f.status()["saltDigest"].clone();
    assert_eq!(digest.as_str().unwrap().len(), 16);
    let running = f.change_until("P1");
    assert_eq!((changing(), f.status()["saltDigest"].clone()), (json!(true), digest.clone()));
    f.off("pause-P1");
    running.join().unwrap().unwrap();
    assert_eq!(changing(), false);
    assert_ne!(f.status()["saltDigest"], digest);

    // Refused in each phase.
    let change = |current: &str, new: &str| f.rpc("vault.change_password", json!({ "current": current, "new": new })).unwrap_err();
    change(OLD, "x");
    assert_eq!(changing(), false);
    change(NEW, "");
    assert_eq!(changing(), false);
    f.on("fail-rename");
    change(NEW, "x");
    assert_eq!(changing(), false);
    f.off("fail-rename");

    // A panic sends no answer, so the caller only has the status.
    f.on("pause-P1");
    let _ = std::fs::remove_file(f.hooks().join("reached-P1"));
    let socket = f.d.path("m.sock");
    std::thread::spawn(move || call(socket, Role::App, "vault.change_password", json!({ "current": NEW, "new": "x" }).to_string()));
    wait_until("P1", LONG, || f.hooks().join("reached-P1").exists());
    assert_eq!(changing(), true);
    let before = f.bytes();
    f.on("panic-P1");
    f.off("pause-P1");
    wait_until("the end of the call that panicked", SOON, || changing() == false);
    assert_eq!(f.bytes(), before);
}
