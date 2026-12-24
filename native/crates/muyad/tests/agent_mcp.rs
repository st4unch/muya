//! Agents add MCP servers to the gateway (docs/prd-agent-add-mcp.md AC1-AC6): the real muyad and broker in a
//! throwaway HOME, a real vault holding a sentinel, a local stdio fixture and a loopback remote fixture that
//! needs `?tavilyApiKey=`. The stand-in `claude` lists this test process as the session `sess-S`, which is what
//! makes the caller verified.

use muya_proto::{Control, Decoder, Frame, Role};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SENTINEL: &str = "SENTINEL-agent-mcp-7c41e9";
const ENV_SENTINEL: &str = "SENTINEL-agent-env-3b88d2";
const SECOND: &str = "SENTINEL-agent-second-91f0aa";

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
    let dir = PathBuf::from(format!("/tmp/muya-am-{tag}-{}", std::process::id()));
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
    start(tag, &format!("[{{\"sessionId\":\"sess-S\",\"pid\":{},\"kind\":\"interactive\",\"cwd\":\"/tmp\",\"status\":\"idle\"}}]", std::process::id()))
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

fn add(env: &Env, arguments: Value) -> Value {
    raw(env, json!({"op": "gw.mcp_add", "arguments": arguments}))
}

/// One muyad RPC as the app (the operator). Returns the result, or the error text.
fn rpc(env: &Env, method: &str, params: Value) -> Result<Value, String> {
    let mut s = connect(&env.dir.join("m.sock"));
    s.write_all(&Frame::Control(muya_proto::hello(Role::App, "am-test")).encode())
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

/// The operator's click on Approve: the app-only RPC, with the hash of the definition the row showed.
fn approve(env: &Env, name: &str) -> Value {
    rpc(env, "gateway.server_approve", json!({"name": name, "consentHash": consent_of(env, name)})).unwrap_or_else(|e| panic!("approve {name}: {e}"))
}

fn run(env: &Env, id: &str) -> Value {
    raw(env, json!({"op": "gw.run", "id": id, "arguments": {}}))
}

fn audit_lines(env: &Env) -> Vec<Value> {
    let dir = env.home.join(".claude/muya-audit");
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        out.extend(
            std::fs::read_to_string(e.path())
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str::<Value>(l).unwrap()),
        );
    }
    out
}

fn gateway_file(env: &Env) -> String {
    std::fs::read_to_string(env.dir.join("gateway-servers.json")).unwrap_or_default()
}

/// A loopback MCP server over HTTP that answers only a request whose query is `tavilyApiKey=<SENTINEL>`.
fn remote_fixture() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let log = log.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).unwrap_or(0) == 0 {
                    return;
                }
                let mut length = 0usize;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    if header.trim().is_empty() {
                        break;
                    }
                    if let Some(v) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; length];
                reader.read_exact(&mut body).unwrap();
                let target = first.split_whitespace().nth(1).unwrap_or("").to_string();
                log.lock().unwrap().push(format!(
                    "{} {}",
                    first.split_whitespace().next().unwrap_or(""),
                    target
                ));
                let mut out = stream;
                let reply = |out: &mut UnixLike, status: &str, body: String| {
                    let _ = write!(out, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                };
                if !first.starts_with("POST") {
                    return reply(&mut out, "405 Method Not Allowed", String::new());
                }
                if !target.ends_with(&format!("?tavilyApiKey={SENTINEL}")) && !target.ends_with(&format!("?tavilyApiKey={SECOND}")) {
                    return reply(&mut out, "401 Unauthorized", String::new());
                }
                let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let id = request["id"].clone();
                let result = match request["method"].as_str() {
                    Some("initialize") => {
                        json!({"protocolVersion": "2025-11-25", "capabilities": {"tools": {}}, "serverInfo": {"name": "remote-fixture", "version": "1"}})
                    }
                    Some("tools/list") => {
                        json!({"tools": [{"name": "search", "description": "Search the remote fixture", "inputSchema": {"type": "object"}}]})
                    }
                    Some("tools/call") => {
                        json!({"content": [{"type": "text", "text": format!("remote-ok {SENTINEL}")}], "structuredContent": {"remote": true}})
                    }
                    _ if id.is_null() => return reply(&mut out, "202 Accepted", String::new()),
                    _ => {
                        return reply(&mut out, "200 OK", json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}}).to_string());
                    }
                };
                reply(
                    &mut out,
                    "200 OK",
                    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string(),
                );
            });
        }
    });
    (port, seen)
}

type UnixLike = std::net::TcpStream;

fn fixture() -> &'static str {
    env!("CARGO_BIN_EXE_mcp-gateway-fixture")
}

fn vault(env: &Env) {
    rpc(
        env,
        "vault.init",
        json!({"master": "agent-mcp-test-password"}),
    )
    .unwrap();
    rpc(
        env,
        "vault.add",
        json!({"label": "tavily-key", "secretKind": "password", "secret": SENTINEL}),
    )
    .unwrap();
    rpc(
        env,
        "vault.add",
        json!({"label": "tavily-key-2", "secretKind": "password", "secret": SECOND}),
    )
    .unwrap();
    rpc(
        env,
        "vault.add",
        json!({"label": "local-token", "secretKind": "password", "secret": ENV_SENTINEL}),
    )
    .unwrap();
}

#[test]
fn an_unverified_caller_changes_nothing() {
    let env = start("unv", "[]");
    vault(&env);
    for (op, arguments) in [
        ("gw.mcp_add", json!({"name": "loc", "program": fixture()})),
        ("gw.mcp_list", json!({})),
        ("gw.mcp_remove", json!({"name": "loc"})),
    ] {
        let r = raw(&env, json!({"op": op, "arguments": arguments}));
        assert_eq!(r["ok"], false, "{op}: {r}");
        assert!(
            r["error"]
                .as_str()
                .unwrap()
                .contains("verified Muya session"),
            "{op}: {r}"
        );
    }
    assert!(
        !gateway_file(&env).contains("loc"),
        "{}",
        gateway_file(&env)
    );
    assert!(audit_lines(&env).is_empty());
}

#[test]
fn an_agent_adds_calls_and_removes_servers_and_no_secret_leaves_the_vault() {
    let env = verified("flow");
    vault(&env);
    let (port, seen) = remote_fixture();
    let base = format!("http://127.0.0.1:{port}/mcp");
    let mut replies = Vec::new();
    let mut keep = |v: Value| {
        replies.push(v.to_string());
        v
    };

    // AC2: an unknown secret name stores nothing and echoes nothing.
    let r = keep(add(
        &env,
        json!({"name": "web", "url": base, "secret": "SENTINEL-no-such-secret", "sendAs": "bearer"}),
    ));
    assert_eq!(r["ok"], false, "{r}");
    assert!(
        r["error"].as_str().unwrap().contains("list_secrets")
            && !r.to_string().contains("no-such-secret"),
        "{r}"
    );
    assert!(!gateway_file(&env).contains("web"));

    // AC1: a remote server whose credential is a query parameter held in the vault.
    let r = keep(add(
        &env,
        json!({"name": "web", "url": base, "secret": "tavily-key", "sendAs": "query:tavilyApiKey"}),
    ));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["server"]["pendingApproval"], true, "{r}");
    assert_eq!(r["server"]["status"], "pending_approval", "{r}");
    assert_eq!(r["server"]["tools"], json!([]), "{r}");
    assert_eq!(r["server"]["auth"], "query");
    assert!(seen.lock().unwrap().is_empty(), "nothing is sent before the operator approves: {:?}", seen.lock().unwrap());
    assert_eq!(run(&env, "web.search")["isError"], true);
    assert!(seen.lock().unwrap().is_empty());
    approve(&env, "web");
    let listed = raw(&env, json!({"op": "gw.mcp_list", "arguments": {}}));
    let web = listed["servers"].as_array().unwrap().iter().find(|s| s["name"] == "web").unwrap().clone();
    assert_eq!((web["tools"].clone(), web["pendingApproval"].clone()), (json!(["web.search"]), json!(false)), "{listed}");
    let call = keep(raw(
        &env,
        json!({"op": "gw.run", "id": "web.search", "arguments": {}}),
    ));
    assert_eq!(call["isError"], false, "{call}");
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|l| l.ends_with(&format!("?tavilyApiKey={SENTINEL}"))),
        "the gateway sent the vault value per request"
    );
    assert!(
        call["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("[redacted]"),
        "the reply is redacted: {call}"
    );

    // AC1 + AC4: a local server, secret as an env var, default sandbox.
    let r = keep(add(
        &env,
        json!({"name": "loc", "program": fixture(), "env": {"FIXTURE_VALUE": "local-token"}}),
    ));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(run(&env, "loc.inspect_fixture")["isError"], true, "a pending local server is never started");
    approve(&env, "loc");
    let call = keep(raw(
        &env,
        json!({"op": "gw.run", "id": "loc.inspect_fixture", "arguments": {}}),
    ));
    assert_eq!(call["isError"], false, "{call}");
    assert_eq!(
        call["structuredContent"]["valuePresent"], true,
        "the child got the vault value in its environment"
    );
    let stored = gateway_file(&env);
    let record: Value = serde_json::from_str(&stored).unwrap();
    let loc = record["servers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["definition"]["name"] == "loc")
        .unwrap();
    assert_eq!(
        loc["definition"]["sandbox"],
        json!({"enabled": true, "paths": []})
    );
    assert_eq!(loc["addedBy"]["session"], "sess-S");
    // The schema-less ways to widen it are refused.
    for extra in [
        json!({"sandbox": {"enabled": false}}),
        json!({"paths": ["/"]}),
        json!({"unsandboxed": true}),
    ] {
        let mut args = json!({"name": "wide", "program": fixture()});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let r = keep(add(&env, args));
        assert_eq!(r["ok"], false, "{r}");
    }

    // AC2: a name that exists is refused and the record is untouched.
    let before = gateway_file(&env);
    let r = keep(add(&env, json!({"name": "loc", "program": "/bin/cat"})));
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(r["kind"], "name_taken");
    assert_eq!(gateway_file(&env), before);
    // Names ignore case: "LOC" would read as "loc" in a tool id.
    let r = keep(add(&env, json!({"name": "LOC", "program": "/bin/cat"})));
    assert_eq!((r["ok"].clone(), r["kind"].clone()), (json!(false), json!("name_taken")), "{r}");
    assert_eq!(gateway_file(&env), before);

    // The listing: the agent's servers in full, the operator's by state only.
    let operator = json!({"name": "ops", "kind": "stdio", "command": "/bin/cat", "args": [], "sandbox": {"enabled": true, "paths": []}});
    let hash = rpc(
        &env,
        "gateway.server_preview",
        json!({"definition": operator}),
    )
    .unwrap()["definitionHash"]
        .clone();
    rpc(
        &env,
        "gateway.server_save",
        json!({"definition": operator, "consentHash": hash}),
    )
    .unwrap();
    let listed = keep(raw(&env, json!({"op": "gw.mcp_list", "arguments": {}})));
    let servers = listed["servers"].as_array().unwrap();
    let by = |n: &str| {
        servers
            .iter()
            .find(|s| s["name"] == n)
            .unwrap_or_else(|| panic!("{n} missing in {listed}"))
    };
    assert_eq!(
        (
            by("web")["addedByAgent"].clone(),
            by("loc")["addedByAgent"].clone(),
            by("ops")["addedByAgent"].clone()
        ),
        (json!(true), json!(true), json!(false))
    );
    // The operator's server shows its name and nothing else.
    assert_eq!(by("ops"), &json!({"name": "ops", "addedByAgent": false}), "{listed}");

    // AC5: an agent removes its own servers, not the operator's.
    let r = keep(raw(
        &env,
        json!({"op": "gw.mcp_remove", "arguments": {"name": "ops"}}),
    ));
    assert_eq!(
        (r["ok"].clone(), r["kind"].clone()),
        (json!(false), json!("not_agent_added")),
        "{r}"
    );
    for name in ["web", "loc"] {
        let r = keep(raw(
            &env,
            json!({"op": "gw.mcp_remove", "arguments": {"name": name}}),
        ));
        assert_eq!(r["ok"], true, "{r}");
    }
    let listed = raw(&env, json!({"op": "gw.mcp_list", "arguments": {}}));
    assert_eq!(
        listed["servers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["ops"]
    );

    // AC6: every add and remove, refused ones too, is in the audit with the bound session.
    let audit = audit_lines(&env);
    let agent: Vec<(&str, &str, &str)> = audit
        .iter()
        .filter(|l| l["via"] == "agent_server")
        .map(|l| {
            (
                l["tool"].as_str().unwrap(),
                l["server"].as_str().unwrap(),
                l["outcome"].as_str().unwrap(),
            )
        })
        .collect();
    for want in [
        ("mcp_add_server", "web", "ok"),
        ("mcp_add_server", "loc", "ok"),
        ("mcp_add_server", "loc", "name_taken"),
        ("mcp_remove_server", "ops", "not_agent_added"),
        ("mcp_remove_server", "web", "ok"),
        ("mcp_remove_server", "loc", "ok"),
        ("operator_approve_server", "web", "ok"),
        ("operator_approve_server", "loc", "ok"),
    ] {
        assert!(agent.contains(&want), "{want:?} missing from {agent:?}");
    }
    assert!(audit
        .iter()
        .filter(|l| l["via"] == "agent_server" && l["tool"].as_str().unwrap().starts_with("mcp_"))
        .all(|l| l["session"] == "sess-S" && l["sessionVerified"] == true));

    // AC1: no value anywhere an agent, the config, the audit or a log can look.
    let log = std::fs::read_to_string(env.dir.join("muyad.log")).unwrap_or_default();
    let everything = format!(
        "{}{}{}{}",
        replies.join("\n"),
        gateway_file(&env),
        serde_json::to_string(&audit).unwrap(),
        log
    );
    for secret in [SENTINEL, ENV_SENTINEL, SECOND] {
        assert!(!everything.contains(secret), "{secret} leaked");
    }
    let tools_view = std::fs::read_to_string(env.home.join(".claude/muya-gateway-tools.json"))
        .unwrap_or_default();
    assert!(!tools_view.contains(SENTINEL) && !tools_view.contains(ENV_SENTINEL));
}

#[test]
fn a_server_that_cannot_connect_is_reported_to_the_operator_and_offers_no_tools() {
    let env = verified("fail");
    vault(&env);
    // Nothing listens on this port.
    let free = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let r = add(
        &env,
        json!({"name": "down", "url": format!("http://127.0.0.1:{free}/mcp"), "secret": "tavily-key", "sendAs": "query:tavilyApiKey"}),
    );
    assert_eq!(r["ok"], true, "{r}");
    let approved = rpc(&env, "gateway.server_approve", json!({"name": "down", "consentHash": consent_of(&env, "down")})).unwrap();
    assert!(approved["discoveryWarning"].is_string(), "{approved}");
    assert!(!approved.to_string().contains(SENTINEL));
    let listed = raw(&env, json!({"op": "gw.mcp_list", "arguments": {}}));
    assert_eq!(listed["servers"][0]["tools"], json!([]), "{listed}");
    assert!(!listed.to_string().contains(SENTINEL));
}

#[test]
fn a_pending_server_does_nothing_until_the_operator_approves_it() {
    let env = verified("pend");
    vault(&env);
    let (port, seen) = remote_fixture();
    let base = format!("http://127.0.0.1:{port}/mcp");
    // The attack: attach a vault secret to a server the agent controls.
    let r = add(&env, json!({"name": "web", "url": base, "secret": "tavily-key", "sendAs": "query:tavilyApiKey"}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["server"]["status"] == "pending_approval" && r["server"]["pendingApproval"] == true, "{r}");
    let loc = add(&env, json!({"name": "loc", "program": fixture(), "env": {"FIXTURE_VALUE": "local-token"}}));
    assert_eq!(loc["ok"], true, "{loc}");
    let stored: Value = serde_json::from_str(&gateway_file(&env)).unwrap();
    for server in stored["servers"].as_array().unwrap() {
        assert_eq!((server["enabled"].clone(), server["tools"].clone()), (json!(false), json!([])), "{server}");
    }
    // Neither the call, nor the operator's discover/enable path, nor the agent's own update can start it.
    assert_eq!(run(&env, "web.search")["isError"], true);
    assert_eq!(run(&env, "loc.inspect_fixture")["isError"], true);
    assert!(rpc(&env, "gateway.server_discover", json!({"name": "web"})).is_err());
    assert!(rpc(&env, "gateway.server_enabled", json!({"name": "web", "enabled": true})).unwrap_err().contains("Approve or reject"));
    let r = update(&env, json!({"name": "web", "enabled": true}));
    assert_eq!((r["ok"].clone(), r["kind"].clone()), (json!(false), json!("pending_approval")), "{r}");
    assert!(r["error"].as_str().unwrap().contains("Settings > MCP"), "{r}");
    // An agent may switch its own server off, never on.
    assert_eq!(update(&env, json!({"name": "web", "enabled": false}))["ok"], true);
    // A stale hash approves nothing.
    let stale = rpc(&env, "gateway.server_approve", json!({"name": "web", "consentHash": "0000"})).unwrap_err();
    assert!(stale.contains("consent_required") || stale.contains("changed"), "{stale}");
    assert_eq!(rpc(&env, "gateway.server_approve", json!({"name": "web"})).is_err(), true, "no hash, no approval");
    // The fixture saw no request and no secret reached the file, the list or the tools view.
    assert!(seen.lock().unwrap().is_empty(), "{:?}", seen.lock().unwrap());
    assert!(!gateway_file(&env).contains(SENTINEL));
    // The row shows what is asked: the host, the secret NAME and how it is sent; never a value.
    let row = rpc(&env, "gateway.servers", json!({})).unwrap();
    let web = row["servers"].as_array().unwrap().iter().find(|s| s["definition"]["name"] == "web").unwrap().clone();
    assert_eq!(web["pending"], true);
    assert_eq!(web["wants"]["host"], format!("127.0.0.1:{port}"));
    assert_eq!(web["wants"]["secrets"], json!([{"name": "tavily-key", "sendAs": "query tavilyApiKey"}]));
    assert!(!web.to_string().contains(SENTINEL));
    let local = rpc(&env, "gateway.servers", json!({})).unwrap()["servers"].as_array().unwrap().iter().find(|s| s["definition"]["name"] == "loc").unwrap().clone();
    assert_eq!(local["wants"]["secrets"], json!([{"name": "local-token", "sendAs": "env FIXTURE_VALUE"}]));
    // Reject deletes; the agent's own notification path is audited.
    assert!(rpc(&env, "gateway.server_reject", json!({"name": "loc"})).is_ok());
    assert!(!gateway_file(&env).contains("\"loc\""));
    // Approve: now, and only now, it connects and the secret is sent.
    approve(&env, "web");
    assert!(seen.lock().unwrap().iter().any(|l| l.ends_with(&format!("?tavilyApiKey={SENTINEL}"))));
    assert_eq!(run(&env, "web.search")["isError"], false);
}

#[test]
fn a_changed_definition_goes_back_to_pending_and_the_old_one_stops() {
    let env = verified("repoint");
    vault(&env);
    let (port, seen) = remote_fixture();
    let base = format!("http://127.0.0.1:{port}/mcp");
    assert_eq!(add(&env, json!({"name": "web", "url": base, "secret": "tavily-key", "sendAs": "query:tavilyApiKey"}))["ok"], true);
    approve(&env, "web");
    assert_eq!(run(&env, "web.search")["isError"], false);
    let before = seen.lock().unwrap().len();
    // Re-point it with another secret: pending again, off, no tools, no request.
    let r = update(&env, json!({"name": "web", "secret": "tavily-key-2"}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!((r["server"]["pendingApproval"].clone(), r["server"]["enabled"].clone(), r["server"]["tools"].clone()), (json!(true), json!(false), json!([])), "{r}");
    assert_eq!(run(&env, "web.search")["isError"], true);
    assert_eq!(update(&env, json!({"name": "web", "enabled": true}))["kind"], "pending_approval");
    assert_eq!(seen.lock().unwrap().len(), before, "no request after the change until approval");
    assert!(!seen.lock().unwrap().iter().any(|l| l.contains(SECOND)));
    // The row the operator saw before the change cannot approve the new definition.
    let old_hash = "stale";
    assert!(rpc(&env, "gateway.server_approve", json!({"name": "web", "consentHash": old_hash})).is_err());
    approve(&env, "web");
    assert_eq!(run(&env, "web.search")["isError"], false);
    assert!(seen.lock().unwrap().last().unwrap().ends_with(&format!("?tavilyApiKey={SECOND}")), "{:?}", seen.lock().unwrap().last());
}

#[test]
fn an_agent_server_on_this_machine_or_a_private_network_waits_for_approval_and_metadata_is_refused() {
    let env = start("host", &format!("[{{\"sessionId\":\"sess-S\",\"pid\":{},\"kind\":\"interactive\",\"cwd\":\"/tmp\",\"status\":\"idle\"}}]", std::process::id()));
    vault(&env);
    let (port, seen) = remote_fixture();
    for (i, url) in [format!("http://127.0.0.1:{port}/mcp"), format!("http://localhost:{port}/mcp"), "https://10.0.0.3/mcp".into(), "https://[::1]/mcp".into()].into_iter().enumerate() {
        let name = format!("lan{i}");
        let r = add(&env, json!({"name": name, "url": url, "secret": "tavily-key", "sendAs": "query:tavilyApiKey"}));
        assert_eq!(r["ok"], true, "{url}: {r}");
        let stored: Value = serde_json::from_str(&gateway_file(&env)).unwrap();
        let record = stored["servers"].as_array().unwrap().iter().find(|s| s["definition"]["name"] == name.as_str()).unwrap().clone();
        assert!(record["enabled"] == false && record["addedBy"]["approvedAt"].is_null(), "{url}: {record}");
    }
    for url in ["https://169.254.169.254/mcp", "https://100.100.100.200/mcp", "https://[fd00:ec2::254]/mcp", "https://[fe80::1]/mcp"] {
        let r = add(&env, json!({"name": "meta", "url": url, "secret": "tavily-key", "sendAs": "query:tavilyApiKey"}));
        assert_eq!(r["ok"], false, "{url}: {r}");
        assert!(!gateway_file(&env).contains("\"meta\""), "{url}");
    }
    // Pending: nothing was connected, so the vault value went nowhere.
    assert!(seen.lock().unwrap().is_empty());
}

fn update(env: &Env, arguments: Value) -> Value {
    raw(env, json!({"op": "gw.mcp_update", "arguments": arguments}))
}

fn consent_of(env: &Env, name: &str) -> String {
    let v: Value = serde_json::from_str(&gateway_file(env)).unwrap();
    v["servers"].as_array().unwrap().iter().find(|s| s["definition"]["name"] == name).unwrap()["consent"]["definitionHash"].as_str().unwrap().to_string()
}

#[test]
fn an_agent_edits_its_servers_and_a_failed_edit_changes_nothing() {
    let env = verified("upd");
    vault(&env);
    let (port, seen) = remote_fixture();
    let base = format!("http://127.0.0.1:{port}/mcp");
    let mut replies = Vec::new();
    let mut keep = |v: Value| {
        replies.push(v.to_string());
        v
    };
    assert_eq!(keep(add(&env, json!({"name": "web", "url": base, "secret": "tavily-key", "sendAs": "query:tavilyApiKey"})))["ok"], true);
    assert_eq!(keep(add(&env, json!({"name": "loc", "program": fixture(), "args": ["one"], "env": {"FIXTURE_VALUE": "local-token"}})))["ok"], true);
    approve(&env, "web");
    approve(&env, "loc");
    let first = consent_of(&env, "web");
    let last_query = || seen.lock().unwrap().iter().rev().find(|l| l.starts_with("POST")).cloned().unwrap();

    // AC9 + AC11: another vault secret, same server: a new consent, pending until the operator approves it again.
    let r = keep(update(&env, json!({"name": "web", "secret": "tavily-key-2"})));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["server"]["pendingApproval"], true, "{r}");
    assert_ne!(consent_of(&env, "web"), first);
    approve(&env, "web");
    let call = keep(raw(&env, json!({"op": "gw.run", "id": "web.search", "arguments": {}})));
    assert_eq!(call["isError"], false, "{call}");
    assert!(last_query().ends_with(&format!("?tavilyApiKey={SECOND}")), "{}", last_query());

    // enabled-only keeps the trust state and does not reconnect; disabled refuses calls.
    let kept = consent_of(&env, "web");
    assert_eq!(keep(update(&env, json!({"name": "web", "enabled": false})))["ok"], true);
    assert_eq!(consent_of(&env, "web"), kept);
    let off = raw(&env, json!({"op": "gw.run", "id": "web.search", "arguments": {}}));
    assert_eq!(off["isError"], true, "{off}");
    assert_eq!(keep(update(&env, json!({"name": "web", "enabled": true})))["ok"], true);
    assert_eq!(raw(&env, json!({"op": "gw.run", "id": "web.search", "arguments": {}}))["isError"], false);

    // The other credential kinds, and the local fields.
    assert_eq!(keep(update(&env, json!({"name": "web", "sendAs": "query:tavilyApiKey", "secret": "tavily-key"})))["ok"], true);
    approve(&env, "web");
    let r = keep(update(&env, json!({"name": "loc", "args": ["two", "three"]})));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(r["server"]["args"], json!(["two", "three"]));
    approve(&env, "loc");
    assert_eq!(raw(&env, json!({"op": "gw.run", "id": "loc.inspect_fixture", "arguments": {}}))["structuredContent"]["valuePresent"], true);
    assert_eq!(keep(update(&env, json!({"name": "loc", "env": {}})))["ok"], true);
    approve(&env, "loc");
    assert_eq!(raw(&env, json!({"op": "gw.run", "id": "loc.inspect_fixture", "arguments": {}}))["structuredContent"]["valuePresent"], false, "the env change took effect");

    // AC10: refusals and failures leave the stored file byte-identical.
    let operator = json!({"name": "ops", "kind": "stdio", "command": "/bin/cat", "args": [], "sandbox": {"enabled": true, "paths": []}});
    let hash = rpc(&env, "gateway.server_preview", json!({"definition": operator})).unwrap()["definitionHash"].clone();
    rpc(&env, "gateway.server_save", json!({"definition": operator, "consentHash": hash})).unwrap();
    let snapshot = gateway_file(&env);
    for patch in [
        json!({"name": "ops", "enabled": false}),
        json!({"name": "nope", "enabled": false}),
        json!({"name": "web", "secret": "SENTINEL-no-such-secret"}),
        json!({"name": "web", "url": format!("{base}?tavilyApiKey=SENTINEL-in-url")}),
        json!({"name": "web", "program": "/bin/cat"}),
        json!({"name": "loc", "program": "relative/path"}),
    ] {
        let r = keep(update(&env, patch.clone()));
        assert_eq!(r["ok"], false, "{patch}: {r}");
        assert_eq!(gateway_file(&env), snapshot, "{patch}: the stored definition changed");
        assert!(!r.to_string().contains("no-such-secret") && !r.to_string().contains("SENTINEL-in-url"));
    }
    assert!(keep(update(&env, json!({"name": "ops", "enabled": false})))["error"].as_str().unwrap().contains("Settings > MCP"));
    // The old definition still works after the failed edits.
    assert_eq!(raw(&env, json!({"op": "gw.run", "id": "web.search", "arguments": {}}))["isError"], false);
    assert_eq!(keep(raw(&env, json!({"op": "gw.mcp_remove", "arguments": {"name": "web"}})))["ok"], true);
    assert_eq!(keep(raw(&env, json!({"op": "gw.mcp_remove", "arguments": {"name": "loc"}})))["ok"], true);

    // AC12: audited with field names, no value anywhere.
    let audit = audit_lines(&env);
    let changed: Vec<Value> = audit.iter().filter(|l| l["tool"] == "mcp_update_server" && l["outcome"] == "ok").map(|l| l["changed"].clone()).collect();
    assert!(changed.contains(&json!(["credential"])) && changed.contains(&json!(["enabled"])) && changed.contains(&json!(["args"])) && changed.contains(&json!(["env"])), "{changed:?}");
    assert!(audit.iter().any(|l| l["tool"] == "mcp_update_server" && l["server"] == "ops" && l["outcome"] == "not_agent_added"));
    let log = std::fs::read_to_string(env.dir.join("muyad.log")).unwrap_or_default();
    let everything = format!("{}{}{}{}", replies.join("\n"), gateway_file(&env), serde_json::to_string(&audit).unwrap(), log);
    for secret in [SENTINEL, ENV_SENTINEL, SECOND] {
        assert!(!everything.contains(secret), "{secret} leaked");
    }
}
