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
        .env("HOME", &home)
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
    std::fs::create_dir_all(env.home.join(".opencode/bin")).unwrap();
    for executable in ["bin/opencode", ".opencode/bin/opencode"] {
        script(&env.home.join(executable), "#!/bin/sh\necho '[]'\n");
    }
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
        UnixStream::connect(&m).is_ok() && UnixStream::connect(&b).is_ok()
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

fn nested_server(env: &Env, name: &str, flags: &[&str], refs: Value) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/nested_gateway.py");
    let mut args = vec![json!("-I"), json!(fixture), json!(env.dir.join(format!("{name}.log")))];
    args.extend(flags.iter().map(|s| json!(s)));
    let definition = json!({"name": name, "kind": "stdio", "command": "/usr/bin/python3", "args": args, "envRefs": refs, "sandbox": {"enabled": false, "paths": []}});
    let preview = rpc(&env.dir, "gateway.server_preview", json!({"definition": definition})).unwrap();
    let saved = rpc(&env.dir, "gateway.server_save", json!({"definition": definition, "consentHash": preview["definitionHash"]})).unwrap();
    assert!(saved["discoveryWarning"].is_null(), "{saved}");
}

fn inside(env: &Env, name: &str, on: bool) {
    rpc(&env.dir, "gateway.server_search_inside", json!({"name":name,"on":on})).unwrap();
}

fn sidecar(env: &Env, format: &str, name: &str, arguments: Value) -> Value {
    use std::process::Stdio;
    let mut child = Command::new(Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ssh-mcp"))
        .env_clear().env("HOME", &env.home).env("MUYA_SSH_BROKER_SOCK", env.dir.join("b.sock"))
        .env("MUYA_MCP_TEXT_FORMAT", format).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    writeln!(child.stdin.take().unwrap(), "{}", json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}})).unwrap();
    let out = child.wait_with_output().unwrap();
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
    reply["result"].clone()
}

#[test]
fn nested_search_is_opt_in_and_returns_clean_callable_ids_in_both_formats() {
    let env = start("inside");
    let refs = vault_fixture(&env);
    nested_server(&env, "hub", &["dirty"], refs);
    let search = || json!({"query":"get issue tracker", "limit": 5});
    let off = sidecar(&env, "json", "search_tools", search());
    assert!(!off.to_string().contains("hub::"));
    assert!(!env.dir.join("hub.log").exists(), "switch off must not reach the server");
    inside(&env, "hub", true);
    for format in ["json", "toon"] {
        let found = sidecar(&env, format, "search_tools", search());
        assert_eq!(found["isError"], false, "{found}");
        assert!(found["content"][0]["text"].as_str().unwrap().contains("hub::tracker.get_issue"), "{found}");
        assert!(!found.to_string().contains('\u{200b}'));
        assert!(!found.to_string().contains(FIXTURE_SECRET), "{found}");
        if format == "toon" {
            assert!(found["content"][0]["text"].as_str().unwrap().contains("hits["), "{found}");
        }
        if format == "json" {
            let hit = found["structuredContent"]["hits"].as_array().unwrap().iter().find(|h| h["id"] == "hub::tracker.get_issue").unwrap();
            let description = hit["description"].as_str().unwrap();
            assert_eq!(description.chars().count(), 1000);
            assert!(description.starts_with("Get issue [redacted]"));
        }
        let id = "hub::tracker.get_issue";
        let described = sidecar(&env, format, "describe_tool", json!({"id":id}));
        assert_eq!(described["isError"], false, "{described}");
        let issue = sidecar(&env, format, "run_tool", json!({"id":id,"arguments":{"key":"HARBOR-58"}}));
        assert_eq!(issue["structuredContent"]["issue"]["status"], "Blocked", "{issue}");
    }
    let wrong = sidecar(&env, "json", "run_tool", json!({"id":"tracker.get_issue"}));
    assert!(wrong.to_string().contains("<server>::<id>"), "{wrong}");
    nested_server(&env, "hub", &[], json!([]));
    let servers = rpc(&env.dir, "gateway.servers", json!({})).unwrap();
    assert_eq!(servers["servers"][0]["searchInside"], false);
    assert_eq!(servers["servers"][0]["nested"], true);
}

#[test]
fn nested_hang_and_unreadable_server_leave_room_for_working_servers() {
    let env = start("inside-time");
    for (name, flags) in [("a_hang", &["hang"][..]), ("b_bad", &["bad"][..]), ("c_hub", &[][..]), ("d_hub", &["structured"][..])] {
        nested_server(&env, name, flags, json!([]));
        inside(&env, name, true);
    }
    let start = Instant::now();
    let found = sidecar(&env, "json", "search_tools", json!({"query":"get issue", "limit":10}));
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    let payload = &found["structuredContent"];
    let hits = payload["hits"].as_array().unwrap();
    for name in ["c_hub", "d_hub"] {
        assert!(hits.iter().any(|h| h["id"].as_str().is_some_and(|id| id.starts_with(&format!("{name}::")))), "{found}");
    }
    assert_eq!(payload["missing"], json!([{"server":"a_hang","reason":"no answer"},{"server":"b_bad","reason":"its answer could not be read"}]));
}

#[test]
fn nested_policy_checks_both_routes_after_aliases_and_defaults() {
    let env = start("inside-policy");
    nested_server(&env, "hub", &[], json!([]));
    inside(&env, "hub", true);
    let search = raw(&env.dir, json!({"op":"gw.search_inside","query":"get issue"}));
    assert!(search.to_string().contains("hub::tracker.get_issue"), "{search}");
    let outer = |enabled, ask| rpc(&env.dir, "gateway.tool_policy_save", json!({"name":"hub","tool":"run_tool","policy":{"enabled":enabled,"ask":ask,"alias":"go"}})).unwrap();
    let inner = |mode| rpc(&env.dir, "gateway.inner_policy_save", json!({"name":"hub","id":"Tracker.Get_Issue","mode":mode})).unwrap();
    for (enabled, ask, rule, known, expected) in [
        (false, false, json!("on"), true, "off"),
        (true, true, json!("on"), true, "on"),
        (true, true, json!("ask"), true, "ask"),
        (true, true, json!("off"), true, "off"),
        (true, true, Value::Null, true, "ask"),
        (true, false, json!("off"), true, "off"),
        (true, false, json!("ask"), true, "ask"),
        (true, false, json!("on"), true, "on"),
        (true, false, Value::Null, true, "on"),
        (true, false, json!("on"), false, "ask"),
    ] {
        outer(enabled, ask);
        inner(rule);
        for direct in [false, true] {
            let id = if known { "TRACKER.GET_ISSUE" } else { "wiki.create_page" };
            let path = if direct { format!("hub::{id}") } else { "hub.go".into() };
            let args = if direct { json!({"query":"HARBOR-58"}) } else { json!({"id":id,"arguments":{"query":"HARBOR-58"}}) };
            let before = std::fs::read_to_string(env.dir.join("hub.log")).unwrap().lines().count();
            let out = if expected == "ask" {
                let dir = env.dir.clone();
                let call = std::thread::spawn(move || raw(&dir, json!({"op":"gw.run","id":path,"arguments":args})));
                let shown = wait_pending(&env);
                assert_eq!(shown["inner"], json!({"id":id,"server":"hub"}));
                assert_eq!(shown["arguments"], json!({"query":"HARBOR-58"}));
                decide(&env, &shown, shown["hash"].as_str().unwrap(), false).unwrap();
                call.join().unwrap()
            } else {
                run(&env, &path, args)
            };
            match expected {
                "ask" => assert_eq!(kind(&out), Some("approval_denied")),
                "off" => assert_eq!(kind(&out), Some("tool_disabled"), "direct={direct}: {out}"),
                _ => assert_eq!(out["structuredContent"]["issue"]["status"], "Blocked", "{out}"),
            }
            assert_eq!(std::fs::read_to_string(env.dir.join("hub.log")).unwrap().lines().count(), before + usize::from(expected == "on"));
        }
    }
    let listing = rpc(&env.dir, "gateway.tool_policies", json!({"name":"hub"})).unwrap();
    assert_eq!(listing["inner"], json!([{"id":"tracker.get_issue","mode":"on"}]));
    for args in [json!({}), json!({"id":"bad id"}), json!({"id":5}), json!({"id":"tracker.get_issue","tool":"wiki.get_page"})] {
        assert_eq!(kind(&run(&env, "hub.go", args)), Some("invalid_arguments"));
    }
    inner(json!("off"));
    inside(&env, "hub", false);
    rpc(&env.dir, "gateway.tool_policy_save", json!({"name":"hub","tool":"run_tool",
        "policy":{"alias":"go","defaults":{"id":"tracker.get_issue","arguments":{"query":"HARBOR-58"}}}})).unwrap();
    assert_eq!(kind(&run(&env, "hub.go", json!({}))), Some("tool_disabled"),
        "the outer alias and its default id still go through the inner policy when search is off");

}

const FIXTURE_SECRET: &str = "nested-fixture-not-a-real-secret-5072";

fn vault_fixture(env: &Env) -> Value {
    rpc(&env.dir, "vault.init", json!({"master":"nested-fixture-password"})).unwrap();
    rpc(&env.dir, "vault.add", json!({"label":"fixture-token","secretKind":"password","secret":FIXTURE_SECRET})).unwrap();
    json!([{"name":"NESTED_SECRET","vaultRef":"fixture-token"}])
}

#[test]
fn nested_locked_server_is_reported_without_waiting_or_sending() {
    let env = start("inside-locked");
    let refs = vault_fixture(&env);
    nested_server(&env, "locked", &[], refs);
    inside(&env, "locked", true);
    rpc(&env.dir, "vault.lock", json!({})).unwrap();
    let start = Instant::now();
    let found = sidecar(&env, "json", "search_tools", json!({"query":"get issue"}));
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(found["structuredContent"]["missing"], json!([{"server":"locked","reason":"the Password Store is locked"}]));
    let result = sidecar(&env, "json", "describe_tool", json!({"id":"locked::tracker.get_issue"}));
    assert_eq!(kind(&result), Some("vault_locked"));
    assert!(!env.dir.join("locked.log").exists());
}

#[test]
fn nested_describe_without_endpoint_uses_only_the_session_cache() {
    let env = start("inside-cache");
    nested_server(&env, "hub", &["no_describe"], json!([]));
    inside(&env, "hub", true);
    let describe = || sidecar(&env, "json", "describe_tool", json!({"id":"hub::tracker.get_issue"}));
    assert!(describe().to_string().contains("search first"));
    sidecar(&env, "json", "search_tools", json!({"query":"get issue"}));
    assert_eq!(describe()["structuredContent"]["tool"]["inputSchema"]["properties"]["key"]["type"], "string");
    assert_eq!(std::fs::read_to_string(env.dir.join("hub.log")).unwrap().lines().count(), 1);
    inside(&env, "hub", false);
    inside(&env, "hub", true);
    assert!(describe().to_string().contains("search first"));
}
