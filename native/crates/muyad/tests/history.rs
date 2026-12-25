//! The history search in the real daemon with a real Password Store: what it masks, how long it takes, and who has to wait. The stand-in
//! `claude` lists this test process as the session `sess-S` in /w/shop.

use muya_proto::{Control, Decoder, Frame, Role};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

struct Env {
    dir: PathBuf,
    home: PathBuf,
    kids: Vec<Child>,
}

impl Drop for Env {
    fn drop(&mut self) {
        for k in self.kids.iter_mut().rev() {
            let _ = k.kill();
            let _ = k.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn start(tag: &str, sessions: &str) -> Env {
    let dir = PathBuf::from(format!("/tmp/muya-hist-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    std::fs::create_dir_all(home.join("bin")).unwrap();
    let ptyd = Command::new(Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ptyd"))
        .env("MUYA_PTYD_EXIT_WITH_PARENT", "1")
        .arg("--socket")
        .arg(dir.join("p.sock"))
        .spawn()
        .expect("cargo build --workspace first");
    let mut env = Env {
        dir,
        home,
        kids: vec![ptyd],
    };
    let p = env.dir.join("p.sock");
    wait_for("ptyd", || p.exists());
    script(
        &env.home.join("bin/claude"),
        &format!("#!/bin/sh\necho '{sessions}'\n"),
    );
    script(&env.home.join("bin/opencode"), "#!/bin/sh\necho '[]'\n");
    // A Codex that starts but lists nothing. Without it a Codex installed on this Mac would be asked.
    script(&env.home.join("bin/codex"), "#!/bin/sh\n[ \"$2\" = --help ]\n");
    let muyad = Command::new(env!("CARGO_BIN_EXE_muyad"))
        .env_clear()
        .env("HOME", &env.home)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", env.home.join("bin").display()),
        )
        .env("MUYA_SSH_BROKER_SOCK", env.dir.join("b.sock"))
        .arg("--socket")
        .arg(env.dir.join("m.sock"))
        .arg("--ptyd")
        .arg(&p)
        .arg("--broker")
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    env.kids.push(muyad);
    let (m, b) = (env.dir.join("m.sock"), env.dir.join("b.sock"));
    wait_for("muyad + broker sockets", || {
        UnixStream::connect(&m).is_ok() && UnixStream::connect(&b).is_ok()
    });
    env
}

/// An environment in which this process is the verified session `sess-S`.
fn verified(tag: &str) -> Env {
    start(tag, &format!("[{{\"sessionId\":\"sess-S\",\"pid\":{},\"kind\":\"interactive\",\"cwd\":\"/w/shop\",\"status\":\"idle\"}}]", std::process::id()))
}

fn connect(p: &Path) -> UnixStream {
    let s = UnixStream::connect(p).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(45))).unwrap();
    s
}

fn raw(env: &Env, req: Value) -> Value {
    let mut s = connect(&env.dir.join("b.sock"));
    writeln!(s, "{req}").unwrap();
    let mut out = String::new();
    BufReader::new(s).read_line(&mut out).unwrap();
    serde_json::from_str(out.trim_end()).unwrap_or_else(|_| panic!("not JSON: {out}"))
}

/// One muyad RPC as the app (the operator). Returns the result, or the error text.
fn rpc(env: &Env, method: &str, params: Value) -> Result<Value, String> {
    let mut s = connect(&env.dir.join("m.sock"));
    s.write_all(&Frame::Control(muya_proto::hello(Role::App, "hist-test")).encode())
        .unwrap();
    let mut dec = Decoder::default();
    let mut sent = false;
    loop {
        while let Some(f) = dec.next_frame().unwrap() {
            match f {
                Frame::Control(Control::Welcome { .. }) if !sent => {
                    sent = true;
                    let c = Control::Rpc {
                        req: 1,
                        method: method.into(),
                        params: params.to_string(),
                    };
                    s.write_all(&Frame::Control(c).encode()).unwrap();
                }
                Frame::Control(Control::RpcReply { ok, result, .. }) => {
                    return if ok {
                        Ok(serde_json::from_str(&result).unwrap_or(Value::Null))
                    } else {
                        Err(result)
                    };
                }
                _ => {}
            }
        }
        let mut buf = [0u8; 65536];
        let n = s.read(&mut buf).unwrap();
        assert!(n > 0, "muyad closed");
        dec.push(&buf[..n]);
    }
}

fn said(text: &str) -> String {
    format!("{}\n", json!({"type": "user", "cwd": "/w/shop", "timestamp": "2026-12-01T10:00:00Z", "message": {"role": "user", "content": text}}))
}

fn write(env: &Env, id: &str, text: &str) {
    let dir = env.home.join(".claude/projects/-w-shop");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{id}.jsonl")), text).unwrap();
}

fn search(env: &Env, args: Value) -> Value {
    raw(env, json!({"op": "search_history", "resource_args": args}))
}

fn count(r: &Value) -> usize {
    r["data"]["sessions"].as_array().unwrap_or_else(|| panic!("{r}")).len()
}

#[test]
fn what_the_password_store_holds_is_masked_as_the_store_changes() {
    let env = verified("mask");
    write(&env, "a", &said("the router takes quagga-7731-lemur"));
    write(&env, "b", &said("the printer takes numbat-5520-gecko"));
    rpc(&env, "vault.init", json!({"master": "correct horse battery staple"})).unwrap();
    let save = |label: &str, value: &str| rpc(&env, "vault.save", json!({"label": label, "username": "u", "secretKind": "password", "secret": value})).unwrap();
    save("router", "quagga-7731-lemur");
    assert_eq!((count(&search(&env, json!({"query": "quagga"}))), count(&search(&env, json!({"query": "numbat"})))), (0, 1));
    // The same question after a change of the store. The new entry has the name of an old one, which must not hide it.
    save("router", "numbat-5520-gecko");
    assert_eq!((count(&search(&env, json!({"query": "quagga"}))), count(&search(&env, json!({"query": "numbat"})))), (0, 0));
    let r = search(&env, json!({"query": "takes"}));
    assert!(count(&r) == 2 && r["data"].get("masking").is_none() && !r.to_string().contains("quagga") && !r.to_string().contains("numbat"), "{r}");
    // The app's own search finds and shows it, also right after an agent asked the same.
    for ask in [json!({"query": "quagga", "all": true}), json!({"query": "quagga", "all": true, "report": true})] {
        let r = rpc(&env, "sessions.search", ask).unwrap();
        assert!(r.to_string().contains("takes quagga-7731-lemur"), "{r}");
    }
    assert_eq!(count(&search(&env, json!({"query": "quagga"}))), 0);
    rpc(&env, "vault.lock", json!({})).unwrap();
    assert_eq!(search(&env, json!({"query": "takes"}))["data"]["masking"], "patterns");
    let refused = |r: Value| assert!(r["error"].as_str().unwrap_or_default().starts_with("VAULT_LOCKED: "), "{r}");
    refused(search(&env, json!({"query": "takes", "all_folders": true})));
    // A store that nobody can look at is not a store that is not there.
    let claude = env.home.join(".claude");
    let mode = |m: u32| std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    let r = search(&env, json!({"query": "takes", "all_folders": true}));
    mode(0o700);
    refused(r);
}

/// The names come from Codex itself; the conversations do not.
#[test]
fn a_codex_that_does_not_list_costs_only_the_names() {
    let env = verified("codex");
    // No store on this Mac, so nothing is refused.
    write(&env, "a", &said("a tapir"));
    let dir = env.home.join(".codex/sessions/2026/12/01");
    std::fs::create_dir_all(&dir).unwrap();
    let id = "019a0000-0000-7000-8000-000000000001";
    let said = json!({"type": "response_item", "timestamp": "2026-12-01T10:00:00Z", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "a tapir"}]}});
    std::fs::write(dir.join(format!("rollout-2026-12-01T10-00-00-{id}.jsonl")), format!("{}\n{said}\n", json!({"type": "session_meta", "payload": {"id": id, "cwd": "/w/shop"}}))).unwrap();
    let r = search(&env, json!({"query": "tapir", "all_folders": true}));
    assert!(count(&r) == 2 && r["data"]["notes"].to_string().contains("Codex did not list"), "{r}");
    assert!(!search(&env, json!({"query": "tapir", "agent": "claude"}))["data"]["notes"].to_string().contains("Codex did not list"));
}

/// A reading has a limit of time, few go on at once, and none for one that is gone.
#[test]
fn a_long_reading_ends_waits_its_turn_and_stops_with_its_caller() {
    let env = verified("read");
    // Every line is parsed on the way back to the last message that is no tool's.
    let tool = format!("{}\n", json!({"type": "user", "cwd": "/w/shop", "message": {"role": "user", "content": [{"type": "tool_result", "content": "x"}]}}));
    write(&env, "long", &tool.repeat((480 << 20) / tool.len()));
    write(&env, "small", &said("a tapir"));
    let ask = |session: &str| {
        let mut s = connect(&env.dir.join("b.sock"));
        writeln!(s, "{}", json!({"op": "read_history", "resource_args": {"session": session}})).unwrap();
        s
    };
    let answer = |s: UnixStream| -> Value {
        let mut out = String::new();
        BufReader::new(s).read_line(&mut out).unwrap();
        serde_json::from_str(&out).unwrap()
    };
    assert_eq!(answer(ask("small"))["ok"], true);
    let t = Instant::now();
    let long = [ask("long"), ask("long")];
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(answer(ask("small"))["ok"], true);
    let waited = t.elapsed();
    for r in long.map(answer) {
        assert!(r["error"].as_str().unwrap_or_default().contains("no time to read"), "{r}");
    }
    assert!((Duration::from_secs(9)..Duration::from_secs(18)).contains(&waited), "it waited for one of the two: {waited:?}");
    // The callers leave: their turns are over at once.
    let t = Instant::now();
    let gone = [ask("long"), ask("long")];
    std::thread::sleep(Duration::from_millis(500));
    drop(gone);
    assert_eq!(answer(ask("small"))["ok"], true);
    assert!(t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
}

#[test]
fn the_page_can_send_filters_and_get_a_report() {
    let env = verified("page");
    write(&env, "a", &said("a tapir"));
    std::fs::create_dir_all(env.home.join(".local/share/opencode")).unwrap();
    std::fs::write(env.home.join(".local/share/opencode/opencode.db"), "no database").unwrap();
    let ask = |filter: Value| rpc(&env, "sessions.search", json!({"query": "tapir", "all": true, "report": true, "filter": filter})).unwrap();
    let r = ask(json!({"folder": "shop", "keep": []}));
    assert_eq!((&r["total"], &r["complete"], &r["unreadable"], &r["matches"][0]["sessionId"]), (&json!(1), &json!(true), &json!(["opencode"]), &json!("a")), "{r}");
    let r = ask(json!({"folder": "blog", "agent": "claude"}));
    assert_eq!((&r["total"], &r["unreadable"]), (&json!(0), &json!([])), "{r}");
    let r = search(&env, json!({"query": "tapir"}));
    assert!(r["data"]["unreadable"] == json!(["opencode"]) && r["data"]["notes"].to_string().contains("unreadable"), "{r}");
}

/// F5: 10 s and no longer, one after the other, and nothing goes on for one that is gone.
#[test]
fn a_long_search_ends_waits_its_turn_and_stops_with_its_caller() {
    let env = verified("long");
    let line = said(&"filler words ".repeat(40));
    for i in 0..60 {
        write(&env, &format!("big{i}"), &line.repeat(20_000));
    }
    std::thread::sleep(Duration::from_millis(1100));
    write(&env, "small", &said("a tapir and some filler"));
    let ask = |args: Value| {
        let mut s = connect(&env.dir.join("b.sock"));
        writeln!(s, "{}", json!({"op": "search_history", "resource_args": args})).unwrap();
        s
    };
    let answer = |s: UnixStream| -> Value {
        let mut out = String::new();
        BufReader::new(s).read_line(&mut out).unwrap();
        serde_json::from_str(&out).unwrap()
    };
    // Who knows this process is found out first, so that it is no part of the times below.
    assert_eq!(count(&search(&env, json!({"query": "tapir", "agent": "codex"}))), 0);
    let t = Instant::now();
    let long = ask(json!({"query": "filler tapir", "limit": 50}));
    std::thread::sleep(Duration::from_millis(500));
    let r = answer(ask(json!({"query": "tapir", "agent": "codex"})));
    let second = t.elapsed();
    let first = answer(long);
    assert_eq!(count(&r), 0);
    assert!(first["data"]["complete"] == false && first["data"]["more"].is_null() && first["data"]["notes"].to_string().contains("no time"), "{first}");
    assert_eq!(first["data"]["sessions"][0]["session"], "small", "the newest is read first");
    assert!((Duration::from_secs(9)..Duration::from_secs(18)).contains(&second), "it waited for the first, which had 10 s: {second:?}");
    // The caller leaves: its turn is over at once.
    let t = Instant::now();
    let gone = ask(json!({"query": "filler walrus"}));
    std::thread::sleep(Duration::from_millis(500));
    drop(gone);
    let r = answer(ask(json!({"query": "tapir", "agent": "codex"})));
    assert_eq!(count(&r), 0);
    assert!(t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
    // More than can wait are told so.
    let all: Vec<UnixStream> = (0..8).map(|i| ask(json!({"query": format!("filler okapi{i}")}))).collect();
    std::thread::sleep(Duration::from_millis(1500));
    let mut busy = 0;
    for s in all {
        s.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        let mut out = String::new();
        busy += usize::from(BufReader::new(s).read_line(&mut out).is_ok() && out.contains("Other agents are searching"));
    }
    assert_eq!(busy, 3, "one searches, four wait");
}
