//! Per-server tool policies end to end (docs/prd-mcp-layout.md, "per-server tools"): the real muyad and broker in
//! a throwaway HOME, the local stdio fixture as the downstream server, the operator's RPCs and an agent's
//! `gw.*` calls. The fixture counts the calls it receives and echoes the arguments it got, so "called exactly
//! once", "never called" and "defaults merged" are read from the server's own side.

use muya_proto::{Control, Decoder, Frame, Role};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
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
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The stand-in `claude` lists this test process as the session `sess-S`, which makes the caller verified.
fn start(tag: &str) -> Env {
    let dir = PathBuf::from(format!("/tmp/muya-tp-{tag}-{}", std::process::id()));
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
    let sessions = format!("[{{\"sessionId\":\"sess-S\",\"pid\":{},\"kind\":\"interactive\",\"cwd\":\"/tmp\",\"status\":\"idle\"}}]", std::process::id());
    script(
        &env.home.join("bin/claude"),
        &format!("#!/bin/sh\necho '{sessions}'\n"),
    );
    script(&env.home.join("bin/opencode"), "#!/bin/sh\necho '[]'\n");
    let muyad = Command::new(env!("CARGO_BIN_EXE_muyad"))
        .env_clear()
        .env("HOME", &env.home)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", env.home.join("bin").display()),
        )
        .env("MUYA_SSH_BROKER_SOCK", env.dir.join("b.sock"))
        // A call nobody answers gives up after two seconds instead of 45.
        .env("MUYA_TEST_GATEWAY_APPROVAL_MS", "2000")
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
        m.exists() && UnixStream::connect(&b).is_ok()
    });
    env
}

fn connect(p: &Path) -> UnixStream {
    let s = UnixStream::connect(p).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(45))).unwrap();
    s
}

fn raw(dir: &Path, req: Value) -> Value {
    let mut s = connect(&dir.join("b.sock"));
    writeln!(s, "{req}").unwrap();
    let mut out = String::new();
    BufReader::new(s).read_line(&mut out).unwrap();
    serde_json::from_str(out.trim_end()).unwrap_or_else(|_| panic!("not JSON: {out}"))
}

/// One muyad RPC as the app (the operator). Returns the result, or the error text.
fn rpc(dir: &Path, method: &str, params: Value) -> Result<Value, String> {
    let mut s = connect(&dir.join("m.sock"));
    s.write_all(&Frame::Control(muya_proto::hello(Role::App, "tp-test")).encode())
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

fn fixture() -> &'static str {
    env!("CARGO_BIN_EXE_mcp-gateway-fixture")
}

fn gateway_file(dir: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join("gateway-servers.json")).unwrap())
        .unwrap()
}

fn consent_of(dir: &Path, name: &str) -> String {
    gateway_file(dir)["servers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["definition"]["name"] == name)
        .unwrap()["consent"]["definitionHash"]
        .as_str()
        .unwrap()
        .to_string()
}

fn view_ids(env: &Env) -> Vec<String> {
    let text = std::fs::read_to_string(env.home.join(".claude/muya-gateway-tools.json"))
        .unwrap_or_default();
    let view: Value = serde_json::from_str(&text).unwrap_or(json!({"entries": []}));
    view["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap().to_owned())
        .collect()
}

fn audit_lines(env: &Env) -> Vec<Value> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(env.home.join(".claude/muya-audit"))
        .into_iter()
        .flatten()
        .flatten()
    {
        out.extend(
            std::fs::read_to_string(e.path())
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str::<Value>(l).unwrap()),
        );
    }
    out
}

/// A server an agent added, approved by the operator, with its tool discovered.
fn server(tag: &str) -> Env {
    let env = start(tag);
    let added = raw(
        &env.dir,
        json!({"op": "gw.mcp_add", "arguments": {"name": "loc", "program": fixture()}}),
    );
    assert_eq!(added["ok"], true, "{added}");
    rpc(
        &env.dir,
        "gateway.server_approve",
        json!({"name": "loc", "consentHash": consent_of(&env.dir, "loc")}),
    )
    .unwrap();
    assert_eq!(view_ids(&env), ["loc.inspect_fixture"]);
    env
}

fn run(env: &Env, id: &str, arguments: Value) -> Value {
    raw(
        &env.dir,
        json!({"op": "gw.run", "id": id, "arguments": arguments}),
    )
}

fn kind(reply: &Value) -> Option<&str> {
    reply["structuredContent"]["error"]["kind"].as_str()
}

/// What the fixture counted: its own tally of calls, and the arguments it received.
fn seen(reply: &Value) -> (u64, Value) {
    assert_eq!(reply["isError"], false, "{reply}");
    (
        reply["structuredContent"]["calls"].as_u64().unwrap(),
        reply["structuredContent"]["received"].clone(),
    )
}

fn save(env: &Env, policy: Value) -> Result<Value, String> {
    rpc(
        &env.dir,
        "gateway.tool_policy_save",
        json!({"name": "loc", "tool": "inspect_fixture", "policy": policy}),
    )
}

fn wait_pending(env: &Env) -> Value {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        let calls = rpc(&env.dir, "gateway.calls_pending", json!({})).unwrap();
        if let Some(call) = calls["calls"].as_array().and_then(|c| c.first()) {
            return call.clone();
        }
        assert!(Instant::now() < end, "no call is waiting for the operator");
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn pending_count(env: &Env) -> usize {
    rpc(&env.dir, "gateway.calls_pending", json!({})).unwrap()["calls"]
        .as_array()
        .unwrap()
        .len()
}

fn decide(env: &Env, call: &Value, hash: &str, allow: bool) -> Result<Value, String> {
    rpc(
        &env.dir,
        "gateway.call_decide",
        json!({"id": call["id"], "hash": hash, "allow": allow}),
    )
}

#[test]
fn an_alias_and_defaults_reach_the_server_and_a_disabled_tool_is_refused_by_either_name() {
    let env = server("alias");
    assert_eq!(seen(&run(&env, "loc.inspect_fixture", json!({}))).0, 1);

    let listing = rpc(&env.dir, "gateway.tool_policies", json!({"name": "loc"})).unwrap();
    assert_eq!(
        (
            listing["stale"].as_bool(),
            listing["discovered"].as_bool(),
            listing["relay"].as_bool()
        ),
        (Some(false), Some(true), Some(false))
    );
    assert_eq!(listing["tools"][0]["name"], "inspect_fixture");
    assert_eq!(listing["tools"][0]["effectiveName"], "inspect_fixture");
    assert_eq!(listing["tools"][0]["state"], "ok");

    let saved = save(&env, json!({"alias": "look", "description": "Look at the fixture", "enabled": true, "ask": false, "defaults": {"action": "inspect", "delayMs": 7}})).unwrap();
    assert_eq!(
        (
            saved["effectiveName"].as_str(),
            saved["effectiveDescription"].as_str()
        ),
        (Some("look"), Some("Look at the fixture"))
    );
    assert_eq!(view_ids(&env), ["loc.look"]);
    let described = raw(&env.dir, json!({"op": "gw.describe", "id": "loc.look"}));
    assert_eq!(
        described["structuredContent"]["tool"]["description"],
        "Look at the fixture"
    );
    let found = raw(
        &env.dir,
        json!({"op": "gw.search", "query": "look at the fixture", "limit": 3}),
    );
    assert_eq!(found["hits"][0]["id"], "loc.look");

    // By alias and by original id: the same tool, the defaults filled in; an explicit 0 wins.
    let (calls, received) = seen(&run(&env, "loc.look", json!({})));
    assert_eq!(
        (calls, received),
        (2, json!({"action": "inspect", "delayMs": 7}))
    );
    let (calls, received) = seen(&run(&env, "loc.inspect_fixture", json!({})));
    assert_eq!(
        (calls, received),
        (3, json!({"action": "inspect", "delayMs": 7}))
    );
    let (_, received) = seen(&run(&env, "loc.look", json!({"delayMs": 0})));
    assert_eq!(received, json!({"action": "inspect", "delayMs": 0}));
    // A default that breaks the schema is refused when it is saved.
    let refused = save(&env, json!({"defaults": {"delayMs": 5000}})).unwrap_err();
    assert!(
        refused.starts_with("bad: ") && refused.contains("delayMs"),
        "{refused}"
    );

    // The operator turns it off: gone from the view and refused by both names, and the server is not reached.
    save(&env, json!({"alias": "look", "enabled": false})).unwrap();
    assert_eq!(view_ids(&env), Vec::<String>::new());
    for id in ["loc.look", "loc.inspect_fixture"] {
        let reply = run(&env, id, json!({}));
        assert_eq!(
            (reply["isError"].clone(), kind(&reply)),
            (json!(true), Some("tool_disabled")),
            "{id}"
        );
        assert!(reply["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("operator disabled"));
        assert_eq!(reply["muyaAudit"]["decision"], "deny");
        assert_eq!(reply["muyaAudit"]["canonicalTool"], "inspect_fixture");
    }
    assert_eq!(
        kind(&raw(
            &env.dir,
            json!({"op": "gw.describe", "id": "loc.look"})
        )),
        Some("tool_disabled")
    );
    save(&env, json!({"enabled": true})).unwrap();
    assert_eq!(
        seen(&run(&env, "loc.inspect_fixture", json!({}))).0,
        5,
        "turned on again, and only the allowed calls reached it"
    );
}

#[test]
fn ask_every_time_waits_for_the_operator_and_one_approval_is_one_call() {
    let env = server("ask");
    save(
        &env,
        json!({"alias": "look", "ask": true, "defaults": {"action": "inspect"}}),
    )
    .unwrap();
    let listing = rpc(&env.dir, "gateway.tool_policies", json!({"name": "loc"})).unwrap();
    assert_eq!(listing["tools"][0]["ask"], true);

    // Denied: the agent is told, and the server is never called.
    let dir = env.dir.clone();
    let call = std::thread::spawn(move || {
        raw(
            &dir,
            json!({"op": "gw.run", "id": "loc.look", "arguments": {"delayMs": 0}}),
        )
    });
    let pending = wait_pending(&env);
    assert_eq!(
        (
            pending["server"].as_str(),
            pending["tool"].as_str(),
            pending["alias"].as_str(),
            pending["session"].as_str()
        ),
        (
            Some("loc"),
            Some("inspect_fixture"),
            Some("look"),
            Some("sess-S")
        )
    );
    assert_eq!(
        pending["arguments"],
        json!({"action": "inspect", "delayMs": 0})
    );
    let hash = pending["hash"].as_str().unwrap().to_owned();
    let wrong = decide(&env, &pending, "0000", true).unwrap_err();
    assert!(wrong.contains("hash_mismatch"), "{wrong}");
    assert_eq!(pending_count(&env), 1, "a wrong hash answers nothing");
    decide(&env, &pending, &hash, false).unwrap();
    let denied = call.join().unwrap();
    assert_eq!(
        (denied["isError"].clone(), kind(&denied)),
        (json!(true), Some("approval_denied"))
    );
    assert_eq!(pending_count(&env), 0);
    let again = decide(&env, &pending, &hash, true).unwrap_err();
    assert!(
        again.contains("not_found"),
        "an answer is used once: {again}"
    );

    // Approved: called exactly once. The server's own tally is 1, so the denied call never arrived.
    let dir = env.dir.clone();
    let call = std::thread::spawn(move || {
        raw(
            &dir,
            json!({"op": "gw.run", "id": "loc.look", "arguments": {}}),
        )
    });
    let pending = wait_pending(&env);
    decide(&env, &pending, pending["hash"].as_str().unwrap(), true).unwrap();
    let (calls, received) = seen(&call.join().unwrap());
    assert_eq!((calls, received), (1, json!({"action": "inspect"})));
    assert_eq!(pending_count(&env), 0);

    // Unanswered: it times out and the server is not called.
    let dir = env.dir.clone();
    let started = Instant::now();
    let call = std::thread::spawn(move || {
        raw(
            &dir,
            json!({"op": "gw.run", "id": "loc.look", "arguments": {}}),
        )
    });
    let timed_out = call.join().unwrap();
    assert_eq!(kind(&timed_out), Some("approval_timeout"), "{timed_out}");
    assert!(
        started.elapsed() >= Duration::from_millis(1500)
            && started.elapsed() < Duration::from_secs(10)
    );
    assert_eq!(pending_count(&env), 0);
    save(&env, json!({"alias": "look"})).unwrap();
    assert_eq!(
        seen(&run(&env, "loc.look", json!({}))).0,
        2,
        "one approved call and this one: the denied and the timed out never ran"
    );
}

#[test]
fn test_tool_uses_the_same_gate_and_is_audited_without_payloads() {
    let env = server("test");
    save(
        &env,
        json!({"alias": "look", "defaults": {"action": "inspect"}}),
    )
    .unwrap();
    let marker = "SENTINEL-test-tool-payload-5d21";
    let out = rpc(
        &env.dir,
        "gateway.tool_test",
        json!({"name": "loc", "tool": "inspect_fixture", "arguments": {"delayMs": 3}}),
    )
    .unwrap();
    assert_eq!(
        out["result"]["structuredContent"]["received"],
        json!({"action": "inspect", "delayMs": 3})
    );
    assert!(out["durationMs"].as_u64().is_some());
    // With "ask" it still waits for the operator, attributed to the app.
    save(&env, json!({"alias": "look", "ask": true})).unwrap();
    let dir = env.dir.clone();
    let call = std::thread::spawn(move || {
        rpc(
            &dir,
            "gateway.tool_test",
            json!({"name": "loc", "tool": "inspect_fixture", "arguments": {}}),
        )
    });
    let pending = wait_pending(&env);
    assert_eq!(pending["session"], "muya-app");
    decide(&env, &pending, pending["hash"].as_str().unwrap(), true).unwrap();
    assert_eq!(call.join().unwrap().unwrap()["result"]["isError"], false);
    // A disabled tool is refused for the test too.
    save(&env, json!({"enabled": false})).unwrap();
    let refused = rpc(
        &env.dir,
        "gateway.tool_test",
        json!({"name": "loc", "tool": "inspect_fixture", "arguments": {"junk": marker}}),
    )
    .unwrap_err();
    assert!(refused.starts_with("tool_disabled: "), "{refused}");

    let lines = audit_lines(&env);
    let tests: Vec<&Value> = lines.iter().filter(|l| l["via"] == "test").collect();
    assert_eq!(tests.len(), 3, "{lines:?}");
    assert!(tests.iter().all(|l| l["session"] == "muya-app"
        && l["server"] == "loc"
        && l["canonicalTool"] == "inspect_fixture"));
    assert_eq!(
        (tests[0]["outcome"].as_str(), tests[0]["decision"].as_str()),
        (Some("ok"), Some("allow"))
    );
    assert_eq!(
        (tests[1]["outcome"].as_str(), tests[1]["decision"].as_str()),
        (Some("ok"), Some("approved"))
    );
    assert_eq!(
        (tests[2]["outcome"].as_str(), tests[2]["decision"].as_str()),
        (Some("tool_disabled"), Some("deny"))
    );
    assert!(
        !lines.iter().any(|l| l.to_string().contains(marker)),
        "no payload value in the audit"
    );
}

#[test]
fn a_replaced_server_loses_the_policies_and_a_removed_one_takes_them_along() {
    let env = server("stale");
    save(&env, json!({"alias": "look", "ask": true})).unwrap();
    assert_eq!(view_ids(&env), ["loc.look"]);
    // The operator points the name at another program (other arguments).
    let definition = json!({"name": "loc", "kind": "stdio", "command": fixture(), "args": ["--other"], "envRefs": [], "sandbox": {"enabled": true, "paths": []}});
    let preview = rpc(
        &env.dir,
        "gateway.server_preview",
        json!({"definition": definition}),
    )
    .unwrap();
    rpc(
        &env.dir,
        "gateway.server_save",
        json!({"definition": definition, "consentHash": preview["definitionHash"]}),
    )
    .unwrap();
    let listing = rpc(&env.dir, "gateway.tool_policies", json!({"name": "loc"})).unwrap();
    assert_eq!(listing["stale"], true);
    assert_eq!(listing["tools"][0]["ask"], false);
    assert_eq!(view_ids(&env), ["loc.inspect_fixture"]);
    // Not asked, not renamed: the old policies do not apply to the replacement.
    assert_eq!(seen(&run(&env, "loc.inspect_fixture", json!({}))).0, 1);
    assert_eq!(kind(&run(&env, "loc.look", json!({}))), Some("not_found"));
    // The operator's save binds the settings to what runs now.
    save(&env, json!({"alias": "peek"})).unwrap();
    assert_eq!(
        rpc(&env.dir, "gateway.tool_policies", json!({"name": "loc"})).unwrap()["stale"],
        false
    );
    assert_eq!(view_ids(&env), ["loc.peek"]);
    rpc(
        &env.dir,
        "gateway.tool_policy_reset",
        json!({"name": "loc", "tool": "inspect_fixture"}),
    )
    .unwrap();
    assert_eq!(view_ids(&env), ["loc.inspect_fixture"]);
    save(&env, json!({"alias": "peek"})).unwrap();
    rpc(&env.dir, "gateway.server_remove", json!({"name": "loc"})).unwrap();
    let stored: Value = serde_json::from_str(
        &std::fs::read_to_string(env.dir.join("gateway-tool-policies.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(stored["servers"], json!({}));
}
