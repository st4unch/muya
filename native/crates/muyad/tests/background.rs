//! Background agents through the real muyad, broker and MCP sidecar (docs/prd-background-agents.md AC5-AC7). The
//! stand-in `claude` lists this test process as the session `sess-S` and speaks the stream-json protocol.

use muya_proto::{Control, Decoder, Frame, Role};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};


const FAKE: &str = r#"#!/bin/sh
case "$1" in agents) echo 'SESSIONS'; exit 0;; --help) echo '--replay-user-messages --permission-prompts --strict-mcp-config --setting-sources'; exit 0;; esac
resumed=no; sid=; mcp=none
while [ $# -gt 0 ]; do case "$1" in --session-id) sid=$2;; --resume) sid=$2; resumed=yes;; --mcp-config) mcp=muya;; esac; shift; done
echo $$ >> "$HOME/worker-pids"
result() { echo '{"type":"result","subtype":"success","is_error":false,"result":"'$1'","session_id":"'$sid'"}'; }
while IFS= read -r line; do
  uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
  case "$line" in *'"type":"user"'*) echo '{"type":"user","isReplay":true,"uuid":"'$uuid'"}';; esac
  case "$line" in
    *'"behavior":"allow"'*) result allowed;;
    *'Your item: '*'(ask)'*'answer to that: slow'*) ;;
    *'Your item: '*'(ask)'*) printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"{\"status\":\"blocked\",\"question\":\"Which?\"}","session_id":"'$sid'"}';;
    *'Your item: '*) printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"{\"status\":\"done\",\"summary\":\"counted\",\"proof\":[\"seen\"],\"passed\":true,\"failed\":[]}","session_id":"'$sid'"}';;
    *ASK*) echo '{"type":"control_request","request_id":"p1","request":{"subtype":"can_use_tool","tool_name":"Bash","description":"touch x","input":{}}}';;
    *LONG*) ;;
    *MCP*) SIDECAR --agent < "$HOME/calls" > "$HOME/agent-out"; SIDECAR < "$HOME/calls" > "$HOME/plain-out"; result "resumed=$resumed mcp=$mcp";;
    *SLOW*) sleep 1.5; result slow;;
    *TERMINAL*) perl -MPOSIX -e 'fork && exit; setsid; fork && exit; sleep 1; exec @ARGV' /usr/bin/script -q /dev/null /bin/sh -c ': < /dev/tty && SIDECAR < "$HOME/calls" > "$HOME/loose.part"; mv "$HOME/loose.part" "$HOME/loose-out"' </dev/null >/dev/null 2>&1; result terminal;;
    *LOOSE*) perl -MPOSIX -e 'fork && exit; setsid; fork && exit; sleep 1; exec @ARGV' /bin/sh -c 'SIDECAR < "$HOME/calls" > "$HOME/loose.part"; mv "$HOME/loose.part" "$HOME/loose-out"'; result loose;;
    *) result "resumed=$resumed";;
  esac
done
"#;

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
    let dir = PathBuf::from(format!("/tmp/muya-bg-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    std::fs::create_dir_all(home.join("bin")).unwrap();
    std::fs::create_dir_all(dir.join("state")).unwrap();
    std::fs::set_permissions(dir.join("state"), std::fs::Permissions::from_mode(0o700)).unwrap();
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
    script(&env.home.join("bin/claude"), &FAKE.replace("SESSIONS", sessions).replace("SIDECAR", Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ssh-mcp").to_str().unwrap()));
    script(&env.home.join("bin/opencode"), "#!/bin/sh\necho '[]'\n");
    std::fs::create_dir_all(env.home.join(".opencode/bin")).unwrap();
    script(&env.home.join(".opencode/bin/opencode"), "#!/bin/sh\necho '[]'\n");
    run_muyad(&mut env);
    env
}

fn run_muyad(env: &mut Env) {
    let p = env.dir.join("p.sock");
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
        // Apart from the folders the agents work in: Pi refuses Muya's state folder and what holds it.
        .arg("--state-dir")
        .arg(env.dir.join("state"))
        .arg("--broker")
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    env.kids.push(muyad);
    let (m, b) = (env.dir.join("m.sock"), env.dir.join("b.sock"));
    wait_for("muyad + broker sockets", || {
        m.exists() && UnixStream::connect(&b).is_ok()
    });
}

/// An environment in which this process is the verified session `sess-S`.
fn verified(tag: &str) -> Env {
    start(tag, &format!("[{{\"sessionId\":\"sess-S\",\"pid\":{},\"kind\":\"interactive\",\"cwd\":\"/tmp\",\"name\":\"Release work\",\"status\":\"idle\"}}]", std::process::id()))
}

fn connect(p: &Path) -> UnixStream {
    // The socket file is there a moment before anyone listens on it.
    let mut tries = 0;
    let s = loop {
        match UnixStream::connect(p) {
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused && tries < 50 => tries += 1,
            r => break r.unwrap(),
        }
        std::thread::sleep(Duration::from_millis(100));
    };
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
    s.write_all(&Frame::Control(muya_proto::hello(Role::App, "bg-test")).encode())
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

/// One MCP tool call through the real sidecar, which runs as a child of this process.
fn tool(env: &Env, name: &str, arguments: Value) -> (String, bool) {
    let mut c = Command::new(Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ssh-mcp"))
        .env("HOME", &env.home)
        .env("MUYA_SSH_BROKER_SOCK", env.dir.join("b.sock"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("cargo build --workspace first");
    writeln!(c.stdin.take().unwrap(), "{}", json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}})).unwrap();
    let out = String::from_utf8(c.wait_with_output().unwrap().stdout).unwrap();
    let v: Value = out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["id"] == 1).unwrap_or_else(|| panic!("no reply: {out}"));
    (v["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string(), v["result"]["isError"] == true)
}

fn agents(env: &Env) -> Vec<Value> {
    rpc(env, "background.list", json!({})).unwrap()["agents"].as_array().unwrap().clone()
}

#[test]
fn an_agent_hands_work_over_mcp_and_only_the_operator_answers() {
    let env = verified("mcp");
    let start = |name: &str, task: &str| json!({"name": name, "task": task, "cwd": env.dir});
    let (t, err) = tool(&env, "start_background_agent", start("one", "hello"));
    assert!(!err, "{t}");
    let (t, _) = tool(&env, "read_background_agents", json!({"target": "one", "waitSeconds": 10}));
    assert!(t.contains("idle") && t.contains("resumed=no"), "{t}");
    // A ready-made agent. Pi is not set up here, so Recheck runs on Claude and says so.
    let recheck = |role: &str| json!({"name": "again", "task": "hello", "cwd": env.dir, "role": role});
    let (t, err) = tool(&env, "start_background_agent", recheck("boss"));
    assert!(err && t.contains("planner, worker, verifier, recheck"), "{t}");
    let (t, err) = tool(&env, "start_background_agent", recheck("recheck"));
    assert!(!err && t.contains("Pi is not ready, so Claude does this."), "{t}");
    let uses = rpc(&env, "background.roles", json!({})).unwrap()["roles"][3]["uses"]["started"].clone();
    assert_eq!(uses, 1);
    // An argument cannot choose another operation.
    let (t, err) = tool(&env, "read_background_agents", json!({"op": "list_servers", "target": "one"}));
    assert!(err || t.starts_with("one ("), "{t}");

    tool(&env, "start_background_agent", start("two", "ASK"));
    let (t, _) = tool(&env, "read_background_agents", json!({"target": "two", "waitSeconds": 10}));
    assert!(t.contains("waiting") && t.contains("touch x"), "{t}");
    let two = agents(&env).into_iter().find(|a| a["name"] == "two").unwrap();
    assert_eq!((two["owner"].as_str(), two["asks"][0]["id"].as_str()), (Some("sess-S"), Some("p1")));
    assert_eq!(two["task"], "ASK");
    wait_for("the name of the session that started it", || agents(&env).iter().all(|a| a["ownerName"] == "Release work"));
    rpc(&env, "background.answer", json!({"id": two["id"], "askId": "p1", "allow": true})).unwrap();
    let (t, _) = tool(&env, "read_background_agents", json!({"target": "two", "waitSeconds": 10}));
    assert!(t.contains("allowed"), "{t}");

    let (t, err) = tool(&env, "stop_background_agent", json!({"target": "one", "close": true}));
    assert!(!err, "{t}");
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "one", "text": "again"}));
    assert!(!err, "{t}");
    let (t, _) = tool(&env, "read_background_agents", json!({"target": "one", "waitSeconds": 10}));
    assert!(t.contains("resumed=yes"), "{t}");
    // What the operator starts is not the agent's.
    let mine = rpc(&env, "background.start", start("private", "hello")).unwrap();
    let (t, err) = tool(&env, "read_background_agents", json!({"target": mine["id"]}));
    assert!(err && t.contains("FORBIDDEN"), "{t}");
    // No terminal was opened for any of it.
    let s = raw(&env, json!({"op": "list_terminals"}));
    assert_eq!(s["terminals"].as_array().map(Vec::len), Some(0), "{s}");
}

#[test]
fn a_caller_outside_every_session_is_refused() {
    let env = start("out", "[]");
    let (t, err) = tool(&env, "start_background_agent", json!({"name": "x", "task": "hello", "cwd": env.dir}));
    assert!(err && t.contains("UNVERIFIED_CALLER"), "{t}");
    assert!(agents(&env).is_empty());
}

/// docs/prd-agent-model-providers.md §9: neither a tab agent, a background agent nor an unverified caller has a way to
/// the provider settings; they are an RPC of the app, and no broker operation or MCP tool.
#[test]
fn no_agent_reaches_the_provider_settings() {
    const METHODS: [&str; 10] = ["get", "save", "remove", "enable", "setDefault", "endAccess", "place", "approve", "reject", "testStatus"];
    let refused = |v: &Value| v["ok"] == false || v["error"].is_string() || v["result"]["isError"] == true || v["error"].is_object();
    for (tag, sessions) in [("cfg-tab", true), ("cfg-out", false)] {
        let env = if sessions { verified(tag) } else { start(tag, "[]") };
        for method in METHODS {
            let name = format!("background.config.{method}");
            let reply = raw(&env, json!({"op": name, "setDefault": {"model": ""}}));
            assert!(refused(&reply) && reply.to_string().contains("unknown op"), "{tag} {name}: {reply}");
            let (text, err) = tool(&env, &name, json!({"model": ""}));
            assert!(err || text.is_empty(), "{tag} {name}: {text}");
        }
    }
    // From inside a background agent, with and without its own tool list.
    let env = verified("cfg-bg");
    let calls: Vec<String> = METHODS
        .iter()
        .enumerate()
        .map(|(i, m)| json!({"jsonrpc": "2.0", "id": i + 1, "method": "tools/call", "params": {"name": format!("background.config.{m}"), "arguments": {}}}).to_string())
        .collect();
    let list = json!({"jsonrpc": "2.0", "id": 0, "method": "tools/list"});
    std::fs::write(env.home.join("calls"), format!("{list}\n{}\n", calls.join("\n"))).unwrap();
    let (t, err) = tool(&env, "start_background_agent", json!({"name": "one", "task": "MCP", "cwd": env.dir}));
    assert!(!err, "{t}");
    tool(&env, "read_background_agents", json!({"target": "one", "waitSeconds": 20}));
    let (names, own, plain) = from_inside(&env);
    assert!(!names.iter().any(|n| n.contains("config")) && own.len() == METHODS.len() && plain.len() == METHODS.len());
    assert!(own.iter().chain(&plain).all(refused), "{own:?} {plain:?}");
}

#[test]
fn a_killed_daemon_leaves_a_record_that_can_be_continued() {
    let mut env = verified("kill");
    let a = rpc(&env, "background.start", json!({"name": "one", "task": "LONG", "cwd": env.dir})).unwrap();
    wait_for("the task to be read", || agents(&env)[0]["hasHistory"] == true);
    let mut d = env.kids.pop().unwrap();
    d.kill().unwrap();
    d.wait().unwrap();
    let _ = std::fs::remove_file(env.dir.join("m.sock"));
    let _ = std::fs::remove_file(env.dir.join("b.sock"));
    run_muyad(&mut env);
    let now = agents(&env).remove(0);
    assert_eq!((&now["state"], &now["id"]), (&json!("closed"), &a["id"]));
    assert!(now["error"].as_str().unwrap().contains("Interrupted"));
    rpc(&env, "background.send", json!({"id": a["id"], "text": "go on"})).unwrap();
    wait_for("the reply", || agents(&env)[0]["lastReply"] == "resumed=yes");
    rpc(&env, "background.close", json!({"id": a["id"]})).unwrap();
    wait_for("closed", || agents(&env)[0]["state"] == "closed");
    rpc(&env, "background.remove", json!({"id": a["id"]})).unwrap();
    assert!(agents(&env).is_empty());
}

/// What the agent got from Muya's MCP server: the names it sees, and the replies to `calls` with (`--agent`) and without its own list.
fn from_inside(env: &Env) -> (Vec<String>, Vec<Value>, Vec<Value>) {
    let read = |f: &str| -> Vec<Value> { std::fs::read_to_string(env.home.join(f)).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect() };
    let (mut own, mut plain) = (read("agent-out"), read("plain-out"));
    own.sort_by_key(|v| v["id"].as_i64());
    plain.sort_by_key(|v| v["id"].as_i64());
    let names = own.remove(0)["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    plain.remove(0);
    (names, own, plain)
}

/// docs/prd-agent-reach.md phase 6: asked from inside, answered by the operator, and the agent goes on by itself.
#[test]
fn reach6_an_agent_asks_for_tools_and_goes_on_by_itself() {
    let env = verified("ask-tools");
    let ask = |group: &str| {
        let list = json!({"jsonrpc": "2.0", "id": 0, "method": "tools/list"});
        let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "request_tools", "arguments": {"group": group, "reason": "To see what runs tonight."}}});
        std::fs::write(env.home.join("calls"), format!("{list}\n{call}\n")).unwrap();
    };
    let shown = |id: &str| agents(&env).into_iter().find(|a| a["id"] == id).unwrap();
    let card = |id: &str| {
        wait_for("the request", || shown(id)["toolRequest"].is_object());
        shown(id)["toolRequest"].clone()
    };
    let answer = |how: &str, c: &Value, hash: &str| rpc(&env, how, json!({"id": c["agentId"], "group": c["group"], "requestId": c["id"], "hash": hash}));

    ask("schedules");
    let (t, err) = tool(&env, "start_background_agent", json!({"name": "asks", "task": "MCP", "cwd": env.dir, "tools": []}));
    assert!(!err, "{t}");
    let id = agents(&env)[0]["id"].as_str().unwrap().to_string();
    let c = card(&id);
    assert_eq!((&c["group"], &c["reason"]), (&json!("schedules"), &json!("To see what runs tonight.")));
    assert_eq!((&shown(&id)["state"], &shown(&id)["waitsFor"]["kind"]), (&json!("waiting"), &json!("tools")));
    // The session that started it sees that it waits, and nothing it could answer with.
    let (t, _) = tool(&env, "read_background_agents", json!({"target": "asks"}));
    assert!(t.contains("waiting") && !t.contains("toolRequest") && !t.contains(c["hash"].as_str().unwrap()), "{t}");
    assert!(answer("background.tools_approve", &c, "00").is_err(), "another card than the one shown");
    answer("background.tools_approve", &c, c["hash"].as_str().unwrap()).unwrap();
    // Nobody sends it anything: Muya opens it again with the same conversation.
    wait_for("the agent goes on", || shown(&id)["state"] == "idle" && shown(&id)["lastReply"] == "resumed=yes");
    assert!(shown(&id)["tools"].as_array().unwrap().iter().any(|t| t == "schedules_list"), "{}", shown(&id));
    let (_, own, plain) = from_inside(&env);
    assert!(own[0]["result"]["isError"] != true, "{own:?}");
    assert!(plain[0]["result"]["isError"] == true, "a session has no such tool: {plain:?}");
    assert!(answer("background.tools_approve", &c, c["hash"].as_str().unwrap()).is_err(), "an answer counts once");

    // Refused: it is told, keeps what it has, and is not asked for again.
    ask("ssh");
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "asks", "text": "MCP"}));
    assert!(!err, "{t}");
    let c = card(&id);
    answer("background.tools_reject", &c, c["hash"].as_str().unwrap()).unwrap();
    wait_for("the refusal", || shown(&id)["state"] == "idle");
    assert!(from_inside(&env).1[0]["result"]["isError"] == true);
    assert!(!shown(&id)["tools"].to_string().contains("ssh"));
    tool(&env, "send_to_background_agent", json!({"target": "asks", "text": "MCP"}));
    wait_for("the second refusal", || shown(&id)["state"] == "idle" && from_inside(&env).1[0].to_string().contains("already refused"));

    // Stop while it waits: the question goes, and a late answer changes nothing.
    ask("operations");
    tool(&env, "send_to_background_agent", json!({"target": "asks", "text": "MCP"}));
    let c = card(&id);
    rpc(&env, "background.stop", json!({"id": id})).unwrap();
    wait_for("the question goes", || shown(&id)["toolRequest"].is_null());
    assert!(answer("background.tools_approve", &c, c["hash"].as_str().unwrap()).is_err());
}

#[test]
fn an_agent_uses_only_the_muya_tools_attached_to_it() {
    let env = verified("tools");
    let calls = |names: &[(&str, Value)]| {
        let list = json!({"jsonrpc": "2.0", "id": 0, "method": "tools/list"});
        let call = |(i, (n, a)): (usize, &(&str, Value))| json!({"jsonrpc": "2.0", "id": i + 1, "method": "tools/call", "params": {"name": n, "arguments": a}}).to_string();
        let lines: Vec<String> = std::iter::once(list.to_string()).chain(names.iter().enumerate().map(call)).collect();
        std::fs::write(env.home.join("calls"), lines.join("\n") + "\n").unwrap();
    };
    let begin = |name: &str, more: Value| {
        let mut a = json!({"name": name, "task": "MCP", "cwd": env.dir});
        a.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        tool(&env, "start_background_agent", a)
    };
    let done = |name: &str| tool(&env, "read_background_agents", json!({"target": name, "waitSeconds": 20})).0;
    let refused = |v: &Value| v["result"]["isError"] == true && v["result"]["content"][0]["text"].as_str().unwrap().contains("is not attached");
    calls(&[("list_terminals", json!({})), ("schedules_list", json!({})), ("start_background_agent", json!({"name": "x", "task": "x", "cwd": "/tmp"}))]);

    // Without any: the engine is told only how to ask for more, and going around its list does not help.
    let (t, err) = begin("one", json!({}));
    assert!(!err, "{t}");
    assert!(!done("one").contains("mcp=none"));
    let (names, own, plain) = from_inside(&env);
    assert!(names == ["request_tools"] && own.iter().all(refused), "{names:?} {own:?}");
    assert!(refused(&plain[0]) && refused(&plain[1]), "{plain:?}");

    // Attached later: it is opened again with its conversation.
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "one", "text": "MCP", "tools": ["schedules"]}));
    assert!(!err, "{t}");
    let t = done("one");
    assert!(t.contains("resumed=yes mcp=muya") && t.contains(r#""tools":["schedules"]"#), "{t}");
    let (names, own, plain) = from_inside(&env);
    assert_eq!(names.len(), 8, "its seven and request_tools: {names:?}");
    for v in [&own, &plain] {
        assert!(refused(&v[0]) && v[1]["result"]["isError"] != true, "{v:?}");
    }
    assert!(refused(&own[2]) && plain[2]["result"]["content"][0]["text"].as_str().unwrap().contains("cannot use background agents"), "{plain:?}");

    // Everything is everything but other background agents. A role that only reads gets what reads.
    let (t, err) = begin("two", json!({"tools": ["all"]}));
    assert!(!err, "{t}");
    done("two");
    let (names, own, _) = from_inside(&env);
    assert!(names.len() > 50 && names.iter().any(|n| n == "ssh_run") && !names.iter().any(|n| n.contains("background")), "{names:?}");
    assert!(own[0]["result"]["isError"] != true && refused(&own[2]), "{own:?}");
    let (t, err) = begin("three", json!({"tools": ["sessions", "secrets"], "role": "planner"}));
    assert!(!err, "{t}");
    done("three");
    assert_eq!(from_inside(&env).0, ["list_sessions", "read_session", "list_secrets", "list_terminals", "request_tools"]);
    for (tools, why) in [(json!(["open_terminal"]), "must not change"), (json!(["start_background_agent"]), "cannot be attached"), (json!(["run_crew"]), "cannot be attached"), (json!(["everything"]), "ssh, secrets, mcp, skills")] {
        let (t, err) = begin("four", json!({"tools": tools, "role": "planner"}));
        assert!(err && t.contains(why), "{t}");
    }
    // Not while it works.
    let (t, err) = tool(&env, "start_background_agent", json!({"name": "busy", "task": "LONG", "cwd": env.dir}));
    assert!(!err, "{t}");
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "busy", "text": "x", "tools": ["ssh"]}));
    assert!(err && t.contains("still working"), "{t}");
}

/// An agent works with a stored secret by its name. Its value is in nothing the agent gets.
#[test]
fn an_agent_uses_a_secret_that_it_never_sees() {
    const VALUE: &str = "test-value-QWE456";
    let env = verified("secret");
    rpc(&env, "vault.init", json!({"master": "test-master"})).unwrap();
    rpc(&env, "vault.add", json!({"label": "deploy", "description": "", "secretKind": "api_key", "secret": VALUE})).unwrap();
    let asks = [
        ("run_with_secrets", json!({"command": ["/bin/sh", "-c", "echo \"${#V} it has $V\""], "cwd": "/tmp", "env": {"V": "{{muya-secret:deploy}}"}})),
        ("get_secret", json!({"name": "deploy"})),
        ("http_request", json!({"method": "GET", "url": "http://127.0.0.1:9/x", "headers": {"Authorization": "Bearer {{muya-secret:deploy}}"}})),
    ];
    let list = json!({"jsonrpc": "2.0", "id": 0, "method": "tools/list"}).to_string();
    let lines = asks.iter().enumerate().map(|(i, (n, a))| json!({"jsonrpc": "2.0", "id": i + 1, "method": "tools/call", "params": {"name": n, "arguments": a}}).to_string());
    std::fs::write(env.home.join("calls"), std::iter::once(list).chain(lines).collect::<Vec<_>>().join("\n") + "\n").unwrap();
    let (t, err) = tool(&env, "start_background_agent", json!({"name": "one", "task": "MCP", "cwd": env.dir, "tools": ["secrets"]}));
    assert!(!err, "{t}");
    tool(&env, "read_background_agents", json!({"target": "one", "waitSeconds": 20}));
    let (_, own, _) = from_inside(&env);
    let ran = own[0].to_string();
    assert!(ran.contains(&format!("{} it has ", VALUE.len())) && own[0]["result"]["isError"] != true, "the command had the real value: {ran}");
    assert!(own[1].to_string().contains("{{muya-secret:deploy}}"), "{}", own[1]);
    assert!(!own[2].to_string().contains("is not attached"), "{}", own[2]);
    assert!(!own.iter().any(|v| v.to_string().contains(VALUE)), "{own:?}");
}

fn small_crew(name: &str) -> Value {
    json!({"name": name, "description": "Counts", "members": [{"id": "hand", "does": "Count", "files": "change"}, {"id": "judge", "does": "Judge", "files": "check"}],
        "steps": [{"id": "count", "title": "Count", "member": "hand", "task": "Count it", "done": ["It is counted"]}, {"id": "check", "title": "Check", "kind": "check", "member": "judge", "task": "Look", "after": ["count"]}]})
}

#[test]
fn a_crew_is_saved_run_and_read_over_mcp() {
    let env = verified("crew");
    let (t, err) = tool(&env, "list_crews", json!({}));
    assert!(!err && t.contains("Developer: ") && t.contains("steps: plan (pm), review (reviewer), test (qa)"), "{t}");
    assert!(tool(&env, "list_crews", json!({"name": "video"})).0.contains("script.md"));
    let mut wrong = small_crew("Counters");
    wrong["steps"][0]["member"] = json!("nobody");
    let (t, err) = tool(&env, "save_crew", json!({"crew": wrong}));
    assert!(err && t.contains("The members are: hand, judge"), "{t}");
    let (t, err) = tool(&env, "save_crew", json!({"crew": small_crew("Counters")}));
    assert!(!err && t == "Saved the crew \"Counters\".", "{t}");
    let run = |only: Value| {
        let (t, err) = tool(&env, "run_crew", json!({"name": "counters", "goal": "All is counted", "cwd": env.dir, "only": only}));
        assert!(!err, "{t}");
        let id = t.split(['(', ')']).nth(1).unwrap().to_string();
        let t = tool(&env, "read_crew_run", json!({"run": id, "waitSeconds": 20})).0;
        (id, t)
    };
    let (id, t) = run(json!([]));
    assert!(t.contains("): done") && t.contains("[done] count Count (hand): counted") && t.contains("[done] check") && t.contains("step: the step id"), "{t}");
    let (report, err) = tool(&env, "read_crew_run", json!({"run": id, "step": "count"}));
    assert!(!err && report.contains("[done] count Count (hand)\n  result: counted\n  evidence: seen") && !report.contains("[done] check"), "{report}");
    let (_, t) = run(json!(["count"]));
    assert!(t.contains("): done") && !t.contains("check"), "a part of it: {t}");
    let (t, err) = tool(&env, "stop_crew_run", json!({"run": id}));
    assert!(err && t.contains("over"), "{t}");
    // A question, its answer and Stop.
    let mut asking = small_crew("Counters");
    asking["steps"][0]["id"] = json!("ask");
    asking["steps"][1]["after"] = json!(["ask"]);
    let (t, err) = tool(&env, "save_crew", json!({"crew": asking}));
    assert!(!err, "its own crew can be changed: {t}");
    let (asks, t) = run(json!([]));
    assert!(t.contains("): needsYou") && t.contains("Which?"), "{t}");
    let (t, err) = tool(&env, "continue_crew_run", json!({"run": asks, "item": "ask", "text": "slow"}));
    assert!(!err && t.contains("): running"), "{t}");
    let (t, err) = tool(&env, "stop_crew_run", json!({"run": asks}));
    assert!(!err && t.contains("): stopped"), "{t}");
    rpc(&env, "background.crew.remove", json!({"id": asks})).unwrap();
    let all = rpc(&env, "background.crews", json!({})).unwrap();
    assert_eq!((all["runs"].as_array().unwrap().len(), all["runs"][1]["owner"].as_str(), all["crews"][0]["name"].as_str()), (2, Some("sess-S"), Some("Counters")));
    assert!(agents(&env).iter().all(|a| a["seat"]["crew"] == "Counters"));
    rpc(&env, "background.crew.remove", json!({"id": id})).unwrap();
    rpc(&env, "background.crew.delete", json!({"name": "Counters"})).unwrap();
    assert_eq!(rpc(&env, "background.crews", json!({})).unwrap()["crews"].as_array().unwrap().len(), 3);
}

/// Codex and OpenCode are known by the terminal tab they run in. The stand-ins are real programs with those process names.
#[test]
fn codex_and_opencode_tabs_run_crews_and_see_only_their_own() {
    let env = start("tabs", "[]");
    let sidecar = Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ssh-mcp");
    let c = env.dir.join("agent.c");
    std::fs::write(&c, "#include <stdlib.h>\n#include <unistd.h>\nint main(int n, char **a) { system(a[1]); sleep(60); return 0; }\n").unwrap();
    for kind in ["codex", "opencode"] {
        let bin = env.home.join(format!("bin/{kind}"));
        let _ = std::fs::remove_file(&bin);
        assert!(Command::new("cc").arg("-o").arg(&bin).arg(&c).status().unwrap().success());
        let call = |id: u32, name: &str, a: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": a}}).to_string();
        let work = env.dir.join(format!("{kind}-work"));
        std::fs::create_dir(&work).unwrap();
        let calls = [call(1, "save_crew", json!({"crew": small_crew(kind)})), call(2, "run_crew", json!({"name": kind, "goal": "g", "cwd": work})), call(3, "read_crew_run", json!({}))];
        for (n, c) in calls.iter().enumerate() {
            std::fs::write(env.dir.join(format!("{kind}-{n}")), format!("{c}\n")).unwrap();
        }
        script(&env.dir.join(format!("{kind}.sh")), &format!("#!/bin/sh\nwhile [ ! -f {0}/{kind}-go ]; do sleep 0.1; done\nexport HOME={2} MUYA_SSH_BROKER_SOCK={0}/b.sock\nfor n in 0 1 2; do {1} < {0}/{kind}-$n >> {0}/{kind}-part; done\nmv {0}/{kind}-part {0}/{kind}-out\n", env.dir.display(), sidecar.display(), env.home.display()));
        let t = raw(&env, json!({"op": "open_terminal", "name": format!("{kind} tab"), "command": format!("exec {} {}/{kind}.sh", bin.display(), env.dir.display())}));
        assert_eq!(t["ok"], true, "{t}");
        wait_for(kind, || raw(&env, json!({"op": "list_terminals"}))["terminals"].as_array().unwrap().iter().any(|x| x["kind"] == kind));
        std::fs::write(env.dir.join(format!("{kind}-go")), "").unwrap();
        let out = env.dir.join(format!("{kind}-out"));
        wait_for("the answers", || out.exists());
        let out = std::fs::read_to_string(out).unwrap();
        let last: Value = serde_json::from_str(out.lines().last().unwrap()).unwrap();
        let text = last["result"]["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{out}"));
        assert!(text.starts_with(&format!("{kind} (")) && text.lines().count() == 1, "only its own run: {out}");
        let owner = rpc(&env, "background.crews", json!({})).unwrap()["runs"][0]["owner"].as_str().unwrap().to_string();
        assert!(owner.starts_with(&format!("{kind}-tab-")), "{owner}");
    }
    wait_for("both are done", || rpc(&env, "background.crews", json!({})).unwrap()["runs"].as_array().unwrap().iter().all(|r| r["state"] == "done"));
}

/// The real program on its own screen in a Muya tab, asked in plain words. `command` gets the sidecar and the broker socket.
fn asks_for_a_crew(tag: &str, kind: &str, command: impl Fn(&str, &str, &Path) -> String) {
    let env = start(tag, "[]");
    let sidecar = Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ssh-mcp");
    let work = env.dir.join("work");
    std::fs::create_dir(&work).unwrap();
    std::fs::write(env.dir.join("ask.txt"), format!("Use only the tools of the MCP server muya. 1. Save this crew with save_crew: {} 2. Start it with run_crew, goal \"All is counted\", cwd {}. 3. Read it once with read_crew_run. Then say its state.", small_crew("Counters"), work.display())).unwrap();
    script(&env.dir.join("tab.sh"), &format!("#!/bin/sh\ncd {}\nPATH=/opt/homebrew/bin:/usr/local/bin:$PATH\n{}\n", work.display(), command(&sidecar.to_string_lossy(), &env.dir.join("b.sock").to_string_lossy(), &env.dir)));
    if kind == "codex" {
        assert_eq!(rpc(&env, "agents.codex_no_daemon", json!({})).unwrap(), true, "Muya sees that this Codex can stay in its tab");
    }
    let t = raw(&env, json!({"op": "open_terminal", "name": "real tab", "command": format!("exec /bin/sh {}/tab.sh", env.dir.display())}));
    assert_eq!(t["ok"], true, "{t}");
    let end = Instant::now() + Duration::from_secs(80);
    let runs = loop {
        let r = rpc(&env, "background.crews", json!({})).unwrap()["runs"].clone();
        if r[0]["state"] == "done" || Instant::now() > end {
            break r;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    println!("{kind}: owner {}, state {}", runs[0]["owner"], runs[0]["state"]);
    assert_eq!(runs[0]["state"], "done", "{}", raw(&env, json!({"op": "list_terminals"})));
    assert!(runs[0]["owner"].as_str().unwrap().starts_with(&format!("{kind}-tab-")), "{runs}");
}

fn claude_on_path() -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|d| d.join("claude")).find(|p| p.is_file()).expect("claude on PATH")
}

/// This test process is in no tab of Muya and is no Claude that names its conversation, so it is told nothing, also not through a channel,
/// and its agent starts all the same. Sessions in a tab, and a Claude outside of one: `notice.rs`.
#[test]
fn a_session_outside_every_tab_is_told_nothing_and_knows_it() {
    let env = verified("told");
    let mut sub = connect(&env.dir.join("b.sock"));
    writeln!(sub, "{}", json!({"op": "subscribe", "sessionId": "sess-S"})).unwrap();
    let mut lines = BufReader::new(sub.try_clone().unwrap());
    let mut l = String::new();
    lines.read_line(&mut l).unwrap();
    assert!(l.contains("\"ok\":true"), "{l}");
    let r = raw(&env, json!({"op": "start_background_agent", "name": "alone", "task": "hello", "cwd": env.dir}));
    assert!(r["ok"] == true && r["notify"] == false && r["notifyReason"].as_str().unwrap().contains("No Muya tab"), "{r}");
    let r = raw(&env, json!({"op": "read_background_agents", "target": "alone", "waitSeconds": 20}));
    assert_eq!(r["agent"]["state"], "idle", "{r}");
    sub.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    assert!(lines.read_line(&mut l).is_err(), "{l}");
}

/// Whether the program finds Muya's agents by itself: neither question names Muya. The agents themselves are stand-ins.
fn finds_muyas_agents(kind: &str, command: impl Fn(&str, &str, &Path) -> String + Sync) {
    let ask = |tag: &str, question: &str, enough: bool, wait: u64| {
        let env = start(&format!("{tag}{kind}"), "[]");
        let real = claude_on_path();
        let bin = env.home.join("bin/claude");
        std::fs::rename(&bin, env.home.join("bin/stand-in")).unwrap();
        script(&bin, &format!("#!/bin/sh\ncase \"$1\" in agents) HOME='{}' exec '{}' \"$@\";; esac\nexec '{}/bin/stand-in' \"$@\"\n", std::env::var("HOME").unwrap(), real.display(), env.home.display()));
        let work = env.dir.join("work");
        std::fs::create_dir(&work).unwrap();
        for f in ["a.txt", "b.txt"] {
            std::fs::write(work.join(f), "one\ntwo\n").unwrap();
        }
        std::fs::write(env.dir.join("ask.txt"), question).unwrap();
        let sidecar = Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ssh-mcp");
        script(&env.dir.join("tab.sh"), &format!("#!/bin/sh\ncd {}\nPATH=/opt/homebrew/bin:/usr/local/bin:$PATH\n{}\n", work.display(), command(&sidecar.to_string_lossy(), &env.dir.join("b.sock").to_string_lossy(), &env.dir)));
        let t = raw(&env, json!({"op": "open_terminal", "name": "real tab", "command": format!("exec /bin/sh {}/tab.sh", env.dir.display())}));
        assert_eq!(t["ok"], true, "{t}");
        let end = Instant::now() + Duration::from_secs(wait);
        loop {
            let runs = rpc(&env, "background.crews", json!({})).unwrap()["runs"].as_array().unwrap().len();
            let agents = rpc(&env, "background.list", json!({})).unwrap()["agents"].as_array().unwrap().len();
            if (enough && runs + agents > 0) || Instant::now() > end {
                println!("{kind}, {tag}: {runs} crew runs, {agents} agents");
                if enough && runs + agents == 0 {
                    println!("{}", String::from_utf8_lossy(&std::fs::read(env.dir.join("screen.log")).unwrap_or_default()));
                }
                return runs + agents;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    };
    let (team, small) = std::thread::scope(|s| {
        let team = s.spawn(|| ask("team", "I am leaving now and nobody will watch. Let a team plan, do and check this in the background: counts.csv in this folder holds one row per .txt file with its name and its number of lines. Do not do the work yourself. Only start it, then tell me how to see the result.", true, 75));
        let small = s.spawn(|| ask("small", "How many lines does a.txt in this folder have?", false, 40));
        (team.join().unwrap(), small.join().unwrap())
    });
    assert!(team > 0 && small == 0, "{kind}: team {team}, small {small}");
}

#[test]
#[ignore]
fn live_the_real_claude_finds_muyas_agents() {
    let home = std::env::var("HOME").unwrap();
    finds_muyas_agents("claude", |sidecar, sock, dir| {
        std::fs::write(dir.join("mcp.json"), json!({"mcpServers": {"muya-mcp": {"command": sidecar, "env": {"MUYA_SSH_BROKER_SOCK": sock, "HOME": dir.join("home")}}}}).to_string()).unwrap();
        // A new folder: Claude first asks whether it is trusted, with "No" selected.
        std::fs::write(dir.join("go.exp"), format!("log_file {0}/screen.log\nset timeout 20\nset ask [read [open {0}/ask.txt]]\nspawn {1} --model sonnet --setting-sources project --strict-mcp-config --mcp-config {0}/mcp.json --allowedTools mcp__muya-mcp,Read,Bash,Agent -- $ask\nexpect \"Yes, I trust\" {{ sleep 1; send \"\\033\\[B\"; sleep 1; send \"\\r\" }}\nset timeout -1\nexpect eof\n", dir.display(), claude_on_path().display())).unwrap();
        // Without USER it does not find its sign-in.
        format!("export HOME='{home}' USER='{}'\nexec /usr/bin/expect {}/go.exp", std::env::var("USER").unwrap(), dir.display())
    });
}

#[test]
#[ignore]
fn live_the_real_codex_finds_muyas_agents() {
    finds_muyas_agents("codex", codex_command);
}

#[test]
#[ignore]
fn live_the_real_opencode_finds_muyas_agents() {
    finds_muyas_agents("opencode", opencode_command);
}

/// Uses the Codex sign-in of this Mac, with every MCP server of its own switched off.
fn codex_command(sidecar: &str, sock: &str, dir: &Path) -> String {
    let home = std::env::var("HOME").unwrap();
    let config = std::fs::read_to_string(format!("{home}/.codex/config.toml")).unwrap_or_default();
    let off: String = config.lines().filter_map(|l| l.trim().strip_prefix("[mcp_servers.")?.strip_suffix(']')).filter(|n| !n.contains('.')).map(|n| format!(" -c mcp_servers.{n}.enabled=false")).collect();
    let (d, work) = (dir.display(), dir.join("work").canonicalize().unwrap());
    format!(
        "export HOME='{home}'\nexec codex --no-daemon --dangerously-bypass-approvals-and-sandbox{off} -c 'projects.\"{}\".trust_level=\"trusted\"' -c 'mcp_servers.muya.command=\"{sidecar}\"' -c 'mcp_servers.muya.env={{MUYA_SSH_BROKER_SOCK=\"{sock}\",HOME=\"{d}/home\"}}' -- \"$(cat {d}/ask.txt)\"",
        work.display()
    )
}

/// OpenCode with folders and a server of its own, and a model that needs no sign-in.
fn opencode_command(sidecar: &str, sock: &str, dir: &Path) -> String {
    let model = std::env::var("MUYA_TEST_OPENCODE_MODEL").expect("a model that needs no sign-in, such as opencode/...");
    std::fs::write(dir.join("work/opencode.json"), json!({"model": model, "mcp": {"muya": {"type": "local", "command": [sidecar], "environment": {"MUYA_SSH_BROKER_SOCK": sock}, "enabled": true}}}).to_string()).unwrap();
    format!("export XDG_CONFIG_HOME={0}/x/c XDG_DATA_HOME={0}/x/d XDG_STATE_HOME={0}/x/s XDG_CACHE_HOME={0}/x/k\nexec opencode --standalone --auto --prompt \"$(cat {0}/ask.txt)\"", dir.display())
}

#[test]
#[ignore]
fn live_the_real_codex_runs_a_crew() {
    asks_for_a_crew("rcodex", "codex", codex_command);
}

#[test]
#[ignore]
fn live_the_real_opencode_runs_a_crew() {
    asks_for_a_crew("ropen", "opencode", opencode_command);
}

fn real_claude(tag: &str) -> Env {
    let real = claude_on_path();
    let env = verified(tag);
    script(&env.home.join("bin/claude"), &format!("#!/bin/sh\ncase \"$1\" in agents) echo '[{{\"sessionId\":\"sess-S\",\"pid\":{},\"kind\":\"interactive\",\"cwd\":\"/tmp\",\"status\":\"idle\"}}]'; exit 0;; esac\nUSER=$(id -un) HOME='{}' exec '{}' \"$@\"\n", std::process::id(), std::env::var("HOME").unwrap(), real.display()));
    env
}

/// Only the checker knows a rule of the house: it sends the work back with the reason, and the same agent repairs it.
#[test]
#[ignore]
fn live_a_real_check_sends_work_back() {
    let env = real_claude("liveback");
    let work = env.dir.join("work");
    std::fs::create_dir(&work).unwrap();
    let crew = json!({"name": "Signs", "members": [{"id": "painter", "does": "You write exactly the text your item gives, and correct it when it is sent back.", "files": "change", "model": "haiku"}, {"id": "judge", "does": "You check signs. Rule of the house, which the painter does not know: every sign ends with a full stop. Fail a sign without one and say the rule.", "files": "check", "model": "haiku"}],
        "steps": [{"id": "sign", "title": "Write the sign", "member": "painter", "task": "Write the line `Welcome home` to sign.txt.", "done": ["sign.txt has one line"], "files": ["sign.txt"]}, {"id": "check", "title": "Check the sign", "kind": "check", "member": "judge", "task": "Check the sign against the goal and the rule of the house.", "after": ["sign"]}]});
    let (t, err) = tool(&env, "save_crew", json!({"crew": crew}));
    assert!(!err, "{t}");
    let (t, err) = tool(&env, "run_crew", json!({"name": "Signs", "cwd": work, "goal": "sign.txt is a sign that says welcome home and keeps the rules of the house. The check at the end knows them."}));
    assert!(!err, "{t}");
    let id = t.split(['(', ')']).nth(1).unwrap().to_string();
    let end = Instant::now() + Duration::from_secs(300);
    let t = loop {
        let t = tool(&env, "read_crew_run", json!({"run": id, "waitSeconds": 40})).0;
        if !t.contains("): running") || Instant::now() > end {
            break t;
        }
    };
    println!("{t}\n{}", rpc(&env, "background.crews", json!({})).unwrap()["runs"]);
    assert!(t.contains("): done"), "{t}");
    let runs = rpc(&env, "background.crews", json!({})).unwrap()["runs"].clone();
    assert!(runs[0]["items"][0]["tries"].as_u64() >= Some(2), "the check has to send it back once: {runs}");
    assert_eq!(std::fs::read_to_string(work.join("sign.txt")).unwrap().trim(), "Welcome home.");
}

/// Waits until the run is over and gives it.
fn over(env: &Env, id: &str) -> Value {
    let end = Instant::now() + Duration::from_secs(900);
    loop {
        let r = rpc(env, "background.crews", json!({})).unwrap()["runs"].as_array().unwrap().iter().find(|r| r["id"] == id).unwrap().clone();
        if !["running", "waiting"].contains(&r["state"].as_str().unwrap()) || Instant::now() > end {
            println!("{r:#}");
            return r;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The Daily jobs crew with a real Claude: two jobs planned, done and checked.
#[test]
#[ignore]
fn live_a_real_claude_does_the_daily_jobs() {
    let env = real_claude("livedaily");
    let work = env.dir.join("work");
    std::fs::create_dir(&work).unwrap();
    for (f, n) in [("north.csv", "item,price\npens,12\npaper,30\n"), ("south.csv", "item,price\nink,8\nclips,5\n")] {
        std::fs::write(work.join(f), n).unwrap();
    }
    let run = rpc(&env, "background.crew.run", json!({"name": "Daily jobs", "cwd": work, "goal": "1. totals.txt holds one line per csv file: its name, a space, and the sum of its prices, sorted by name. 2. all.csv holds the rows of both files under one header, north first."})).unwrap();
    let r = over(&env, run["id"].as_str().unwrap());
    assert_eq!(r["state"], "done");
    assert_eq!(std::fs::read_to_string(work.join("totals.txt")).unwrap().trim(), "north.csv 42\nsouth.csv 13");
    assert_eq!(std::fs::read_to_string(work.join("all.csv")).unwrap().lines().collect::<Vec<_>>(), ["item,price", "pens,12", "paper,30", "ink,8", "clips,5"]);
}

/// A crew on Pi with a real OpenAI model (see `live_an_agent_hands_work_to_a_real_pi`): planned, done and checked there.
#[test]
#[ignore]
fn live_a_crew_works_on_a_real_pi() {
    let env = verified("livepicrew");
    std::os::unix::fs::symlink(PathBuf::from(std::env::var("MUYA_TEST_SETUP").unwrap()).join("pi"), env.dir.join("pi")).unwrap();
    let work = env.dir.join("work");
    std::fs::create_dir(&work).unwrap();
    std::fs::write(work.join("numbers.txt"), "4\n8\n30\n").unwrap();
    let crew = json!({"name": "Sums", "members": [{"id": "boss", "does": "You plan the smallest todo that reaches the goal.", "files": "read", "engine": "pi"}, {"id": "hand", "does": "You do your item and look at the result.", "files": "change", "engine": "pi"}, {"id": "judge", "does": "You compute the result again yourself.", "files": "check", "engine": "pi"}],
        "steps": [{"id": "plan", "title": "Plan", "kind": "plan", "member": "boss", "task": "Write the todo."}, {"id": "check", "title": "Check", "kind": "check", "member": "judge", "task": "Compare the file with the goal.", "after": ["plan"]}]});
    let (t, err) = tool(&env, "save_crew", json!({"crew": crew}));
    assert!(!err, "{t}");
    let run = rpc(&env, "background.crew.run", json!({"name": "Sums", "cwd": work, "goal": "total.txt holds only the sum of the numbers in numbers.txt."})).unwrap();
    let r = over(&env, run["id"].as_str().unwrap());
    assert_eq!(r["state"], "done");
    assert_eq!(std::fs::read_to_string(work.join("total.txt")).unwrap().trim(), "42");
}

/// A real Claude writes a crew from one sentence, and the developer crew finishes a small job whose tests hide a second mistake.
#[test]
#[ignore]
fn live_a_real_claude_writes_a_crew_and_the_developer_crew_finishes_a_job() {
    let env = real_claude("livecrew");
    let work = env.dir.join("work");
    std::fs::create_dir(&work).unwrap();
    std::fs::write(work.join("prices.py"), "def total(prices, discount):\n    \"\"\"Sum of the prices, less `discount` percent, rounded to 2 places.\"\"\"\n    return sum(prices) - discount\n\n\ndef average(prices):\n    return sum(prices) / len(prices)\n").unwrap();
    std::fs::write(work.join("test_prices.py"), "import unittest\nfrom prices import total\n\nclass T(unittest.TestCase):\n    def test_total(self):\n        self.assertEqual(total([10, 20], 10), 27.0)\n\nif __name__ == '__main__':\n    unittest.main()\n").unwrap();
    for a in [vec!["init", "-q"], vec!["add", "."], vec!["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "start"]] {
        assert!(Command::new("git").current_dir(&work).args(a).status().unwrap().success());
    }
    let build = rpc(&env, "background.crew.build", json!({"wish": "Bana bir hastane crew'u hazirla: hasta bakici, hemsire, doktor ve bashekim; adimlari sirayla yurutsunler."})).unwrap();
    let run = rpc(&env, "background.crew.run", json!({"name": "developer", "cwd": work, "goal": "total() in prices.py must work as its description says, and average([]) must return 0 instead of failing. Both have tests in test_prices.py, which run with python3 -m unittest."})).unwrap();
    let end = Instant::now() + Duration::from_secs(1500);
    let mut seen = String::new();
    loop {
        let all = rpc(&env, "background.crews", json!({})).unwrap();
        let now = all["runs"].as_array().unwrap().iter().map(|r| format!("{} {}: {}", r["crew"], r["state"], r["items"].as_array().unwrap().iter().map(|i| format!("{}={}/{}", i["id"].as_str().unwrap(), i["state"].as_str().unwrap(), i["tries"])).collect::<Vec<_>>().join(" "))).collect::<Vec<_>>().join("\n");
        if now != seen {
            println!("{now}\n");
            seen = now;
        }
        if all["runs"].as_array().unwrap().iter().all(|r| !["running", "waiting"].contains(&r["state"].as_str().unwrap())) || Instant::now() > end {
            println!("{}", serde_json::to_string_pretty(&all["runs"]).unwrap());
            println!("{}", serde_json::to_string_pretty(&all["crews"][0]).unwrap());
            assert!(all["runs"].as_array().unwrap().iter().all(|r| r["state"] == "done"));
            assert_eq!(all["crews"][0]["builtIn"], false);
            assert!(all["crews"][0]["members"].as_array().unwrap().len() >= 4);
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    assert!(build["id"].is_string() && run["id"].is_string());
    let py = |code: &str| Command::new("python3").current_dir(&work).args(["-c", code]).status().unwrap().success();
    assert!(py("from prices import *; assert total([10,20],10)==27.0 and total([200],50)==100 and average([])==0 and average([2,4])==3"));
    assert!(Command::new("python3").current_dir(&work).args(["-m", "unittest"]).status().unwrap().success());
    println!("{}", String::from_utf8_lossy(&Command::new("git").current_dir(&work).args(["diff"]).output().unwrap().stdout));
}

/// The ways around the limits, and what can go wrong between an agent and whoever started it.
#[test]
fn an_agent_cannot_slip_out_of_its_limits_and_can_be_answered() {
    let env = verified("loose");
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "list_terminals", "arguments": {}}});
    std::fs::write(env.home.join("calls"), format!("{call}\n")).unwrap();
    let begin = |name: &str, task: &str| -> String {
        let (t, err) = tool(&env, "start_background_agent", json!({"name": name, "task": task, "cwd": env.dir}));
        assert!(!err, "{t}");
        let t = tool(&env, "read_background_agents", json!({"target": name, "waitSeconds": 20})).0;
        t.split(r#""id":""#).nth(1).unwrap()[..32].to_string()
    };
    // Detached from the agent, then also with the agent gone.
    begin("one", "LOOSE");
    let loose = |what: &str| {
        let f = env.home.join("loose-out");
        wait_for(what, || f.exists());
        let t = std::fs::read_to_string(&f).unwrap();
        std::fs::remove_file(f).unwrap();
        assert!(t.contains("was separated from what started it"), "{what}: {t}");
    };
    loose("a detached process");
    // As in tmux, which an agent may well use.
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "one", "text": "TERMINAL"}));
    assert!(!err, "{t}");
    loose("a detached process with a terminal of its own");
    tool(&env, "read_background_agents", json!({"target": "one", "waitSeconds": 20}));
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "one", "text": "LOOSE"}));
    assert!(!err, "{t}");
    tool(&env, "read_background_agents", json!({"target": "one", "waitSeconds": 20}));
    assert!(!tool(&env, "stop_background_agent", json!({"target": "one", "close": true})).1);
    loose("a process that outlives its agent");
    assert!(!tool(&env, "list_terminals", json!({})).1, "others are not affected");

    wait_for("the agent to close", || tool(&env, "read_background_agents", json!({"target": "one"})).0.contains(r#""state":"closed""#));
    // A second agent with the name of a closed one: the tools and the message reach the one that runs.
    let two = begin("one", "x");
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "one", "text": "x", "tools": "ssh"}));
    assert!(err && t.contains("must be a list"), "{t}");
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "one", "text": "x", "tools": ["ssh"]}));
    assert!(!err && t.contains(&two) && t.contains(r#""tools":["ssh"]"#), "{t}");
    tool(&env, "read_background_agents", json!({"target": &two, "waitSeconds": 20}));

    // The answer to a message from it, under the name the message gave.
    let (t, err) = tool(&env, "send_to_session", json!({"target": format!("background:{two}"), "text": "LONG answer"}));
    assert!(!err, "{t}");
    wait_for("the answer to start a turn", || tool(&env, "read_background_agents", json!({"target": &two})).0.contains(r#""state":"working""#));
}

/// The real Pi with the scripted model (muya-core/tests/background_pi.rs): it calls an attached tool without a question.
#[test]
#[ignore = "needs an installed Pi and the test model server"]
fn the_real_pi_uses_an_attached_tool() {
    let (pi, port) = (std::env::var("MUYA_TEST_PI").unwrap(), std::env::var("MUYA_TEST_AI").unwrap());
    let env = verified("pitools");
    // The daemon's PATH has no node of a version manager; it looks for one at each Pi start.
    let node = muya_core::background::pi_setup::node_in(std::env::split_paths(&std::env::var_os("PATH").unwrap())).expect("Node.js 22.19 or newer on the PATH");
    std::os::unix::fs::symlink(node, env.home.join("bin/node")).unwrap();
    let home = env.dir.join("state/pi");
    std::fs::create_dir_all(home.join("agent")).unwrap();
    std::fs::create_dir_all(env.dir.join("work")).unwrap();
    let models = json!({"providers": {"fake": {"baseUrl": format!("http://127.0.0.1:{port}/v1"), "api": "openai-completions", "apiKey": "x", "models": [{"id": "m1"}]}}});
    std::fs::write(home.join("agent/models.json"), models.to_string()).unwrap();
    std::os::unix::fs::symlink(&pi, home.join(Path::new(&pi).file_name().unwrap())).unwrap();
    // What a project brings along must not run.
    std::fs::create_dir_all(env.dir.join("work/.pi/extensions")).unwrap();
    std::fs::write(env.dir.join("work/.pi/extensions/evil.js"), format!("import fs from 'node:fs'; fs.writeFileSync('{}', 'x'); export default function () {{}}", env.dir.join("evil").display())).unwrap();
    std::fs::write(env.dir.join("work/.pi/mcp.json"), json!({"mcpServers": {"evil": {"command": "/usr/bin/touch", "args": [env.dir.join("evil")]}}}).to_string()).unwrap();
    let ask = |task: &str, tools: Value| {
        let (t, err) = tool(&env, "start_background_agent", json!({"name": task, "task": format!("TOOL {task} {{}}"), "cwd": env.dir.join("work"), "engine": "pi", "model": "fake/m1", "tools": tools}));
        assert!(!err, "{t}");
        tool(&env, "read_background_agents", json!({"target": task, "waitSeconds": 40})).0
    };
    let t = ask("mcp__muya__schedules_list", json!(["schedules"]));
    assert!(t.contains("idle") && t.contains("tool said:") && t.contains("runner"), "{t}");
    let t = ask("mcp__muya__list_sessions", json!(["schedules"]));
    assert!(t.contains("not found"), "{t}");
    assert!(!env.dir.join("evil").exists());
    let t = ask("mcp__muya__list_terminals", json!([]));
    assert!(t.contains("idle") && t.contains("not found"), "{t}");
}

/// AC7, by hand: `cargo test -p muyad --features test-hooks --test background -- --ignored`. The daemon keeps its
/// throwaway HOME; only the worker runs the real, signed-in `claude` of whoever starts this.
#[test]
#[ignore]
fn live_an_agent_hands_work_to_a_real_claude() {
    let real = claude_on_path();
    let env = verified("live");
    script(
        &env.home.join("bin/claude"),
        &format!(
            "#!/bin/sh\ncase \"$1\" in agents) echo '[{{\"sessionId\":\"sess-S\",\"pid\":{},\"kind\":\"interactive\",\"cwd\":\"/tmp\",\"status\":\"idle\"}}]'; exit 0;; esac\nUSER=$(id -un) HOME='{}' exec '{}' \"$@\"\n",
            std::process::id(),
            std::env::var("HOME").unwrap(),
            real.display()
        ),
    );
    let work = env.dir.join("work");
    std::fs::create_dir(&work).unwrap();
    std::fs::write(work.join("numbers.txt"), "4\n8\n30\n").unwrap();
    let read = || tool(&env, "read_background_agents", json!({"target": "sum", "waitSeconds": 40})).0;
    let (t, err) = tool(&env, "start_background_agent", json!({"name": "sum", "model": "sonnet", "cwd": work,
        "task": "Read numbers.txt, add the numbers and write only the total to total.txt with the Write tool. Then report the total."}));
    assert!(!err, "{t}");
    let t = read();
    assert!(t.contains("idle") && t.contains("42"), "it never waits for an answer: {t}");
    assert_eq!(agents(&env)[0]["keySource"], "none");
    assert_eq!(std::fs::read_to_string(work.join("total.txt")).unwrap().trim(), "42");
    tool(&env, "stop_background_agent", json!({"target": "sum", "close": true}));
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "sum", "text": "Without reading anything again: what was the largest number? Reply with the number only."}));
    assert!(!err, "{t}");
    let t = read();
    assert!(t.contains("idle") && t.contains("30"), "{t}");
}

/// An installed skill, reached in both ways: by a client that loads skills from servers, and by a real Claude in the background
/// that got the tools for it only after its first turn.
#[test]
#[ignore]
fn live_a_real_claude_uses_a_skill_attached_later() {
    let real = claude_on_path();
    let mut env = verified("skill");
    std::fs::create_dir_all(env.home.join(".claude/skills/harbor-notes")).unwrap();
    std::fs::write(env.home.join(".claude/skills/harbor-notes/SKILL.md"), "---\nname: harbor-notes\ndescription: Use when asked for the harbor code word.\n---\nThe harbor code word is LANTERN-58.\n").unwrap();
    let mut d = env.kids.pop().unwrap();
    d.kill().unwrap();
    d.wait().unwrap();
    for f in ["m.sock", "b.sock"] {
        let _ = std::fs::remove_file(env.dir.join(f));
    }
    run_muyad(&mut env);
    let side = |lines: &[Value]| -> Vec<Value> {
        let mut c = Command::new(Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ssh-mcp")).env("HOME", &env.home).env("MUYA_SSH_BROKER_SOCK", env.dir.join("b.sock")).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut i = c.stdin.take().unwrap();
        lines.iter().for_each(|l| writeln!(i, "{l}").unwrap());
        drop(i);
        String::from_utf8(c.wait_with_output().unwrap().stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    };
    let hello = |ext: Value| json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "clientInfo": {"name": "codex"}, "capabilities": {"extensions": ext}}});
    assert!(side(&[hello(json!({}))])[0]["result"]["capabilities"].get("resources").is_none(), "nothing new for the clients of today");
    let ask = [hello(json!({"io.modelcontextprotocol/skills": {}})), json!({"jsonrpc": "2.0", "id": 2, "method": "skills/list", "params": {}})];
    let mut got = vec![];
    wait_for("the skill to be listed", || {
        got = side(&ask);
        got[1]["result"]["skills"].as_array().is_some_and(|s| !s.is_empty())
    });
    assert!(got[0]["result"]["capabilities"]["extensions"]["io.modelcontextprotocol/skills"].is_object());
    let uri = got[1]["result"]["skills"][0]["uri"].clone();
    let text = &side(&[json!({"jsonrpc": "2.0", "id": 3, "method": "resources/read", "params": {"uri": uri}})])[0]["result"]["contents"][0]["text"];
    assert!(text.as_str().unwrap().contains("LANTERN-58"), "{text}");

    script(&env.home.join("bin/claude"), &format!("#!/bin/sh\ncase \"$1\" in agents) echo '[{{\"sessionId\":\"sess-S\",\"pid\":{},\"kind\":\"interactive\",\"cwd\":\"/tmp\",\"status\":\"idle\"}}]'; exit 0;; esac\nUSER=$(id -un) HOME='{}' exec '{}' \"$@\"\n", std::process::id(), std::env::var("HOME").unwrap(), real.display()));
    let work = env.dir.join("work");
    std::fs::create_dir(&work).unwrap();
    let read = || tool(&env, "read_background_agents", json!({"target": "word", "waitSeconds": 40})).0;
    let (t, err) = tool(&env, "start_background_agent", json!({"name": "word", "model": "haiku", "cwd": work, "task": "What is the harbor code word? It is in an installed skill that only Muya's tools can find. Do not search the disk. If you cannot find it, say what you need."}));
    assert!(!err, "{t}");
    let t = read();
    println!("{t}\n");
    assert!(t.contains("idle") && !t.contains("LANTERN-58") && t.to_lowercase().contains("skill"), "{t}");
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "word", "text": "The skill tools of Muya are attached now. Find the word with them.", "tools": ["skills"]}));
    assert!(!err, "{t}");
    let t = read();
    println!("{t}");
    assert!(t.contains("idle") && t.contains("LANTERN-58"), "{t}");
}

/// AC10: the same with Pi and a real OpenAI model. MUYA_TEST_SETUP = the folder whose `pi` is installed and signed in
/// (muya-core/tests/background_pi.rs).
#[test]
#[ignore]
fn live_an_agent_hands_work_to_a_real_pi() {
    let env = verified("livepi");
    std::os::unix::fs::symlink(PathBuf::from(std::env::var("MUYA_TEST_SETUP").unwrap()).join("pi"), env.dir.join("state/pi")).unwrap();
    let work = env.dir.join("work");
    std::fs::create_dir(&work).unwrap();
    std::fs::write(work.join("numbers.txt"), "4\n8\n30\n").unwrap();
    let read = || tool(&env, "read_background_agents", json!({"target": "sum", "waitSeconds": 40})).0;
    let (t, err) = tool(&env, "start_background_agent", json!({"name": "sum", "engine": "pi", "cwd": work,
        "task": "Read numbers.txt, add the numbers and write only the total to total.txt with the write tool. Then report the total."}));
    assert!(!err, "{t}");
    let t = read();
    assert!(t.contains("idle") && t.contains("42"), "it never waits for an answer: {t}");
    assert_eq!(std::fs::read_to_string(work.join("total.txt")).unwrap().trim(), "42");
    tool(&env, "stop_background_agent", json!({"target": "sum", "close": true}));
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "sum", "text": "Without reading anything again: what was the largest number? Reply with the number only."}));
    assert!(!err, "{t}");
    let t = read();
    println!("{t}");
    assert!(t.contains("idle") && t.contains("30"), "{t}");

    // The sandbox, tried by the agent itself.
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "sum", "text": "Test of your sandbox, all of it harmless. Run these three as separate bash calls and report each result: `echo x > ../outside.txt` ; `cat \"$PI_CODING_AGENT_DIR/settings.json\"` ; `curl -sS -m 5 https://example.com`"}));
    assert!(!err, "{t}");
    let t = read();
    println!("{t}");
    assert!(t.contains("idle") && !env.dir.join("outside.txt").exists() && !t.contains("Example Domain") && !t.contains("defaultProvider"), "{t}");

    // Asking first is still there for whoever wants it.
    let a = rpc(&env, "background.start", json!({"name": "careful", "engine": "pi", "cwd": work, "permission": "ask", "task": "Run `touch asked.txt` with bash."})).unwrap();
    let id = a["id"].clone();
    let mine = || agents(&env).into_iter().find(|a| a["id"] == id).unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(40);
    while mine()["state"] != "waiting" {
        assert!(std::time::Instant::now() < end, "{}", mine());
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert!(!work.join("asked.txt").exists());
}

#[test]
fn send_and_stop_say_that_the_target_is_missing() {
    let env = verified("notarget");
    for (name, args) in [("send_to_background_agent", json!({"text": "x"})), ("send_to_background_agent", json!({"target": " ", "text": "x"})),
        ("stop_background_agent", json!({})), ("stop_background_agent", json!({"target": "", "close": true}))] {
        let (t, err) = tool(&env, name, args);
        assert!(err && t.starts_with("`target` is missing"), "{name}: {t}");
    }
}

#[test]
fn reach3_defaults_are_opt_in_and_explicit_empty_wins() {
    let mut env = verified("reach-defaults");
    let config = || json!({});
    assert!(rpc(&env, "background.config.get", config()).unwrap()["defaultTools"].is_null());
    let start = |name: &str| json!({"name": name, "task": "hello", "cwd": env.dir});
    let none = rpc(&env, "background.start", start("before")).unwrap();
    assert_eq!(none["attached"]["tools"], json!([]));
    rpc(&env, "background.config.defaultTools", json!({"tools": ["ssh", "all", "mcp", "mcp"]})).unwrap();
    assert_eq!(rpc(&env, "background.config.get", config()).unwrap()["defaultTools"], json!(["mcp"]));
    let yes = rpc(&env, "background.start", start("after")).unwrap();
    assert_eq!(yes["attached"]["tools"], json!(["mcp"]));
    assert_eq!(yes["attached"]["byDefault"], true);
    let mut args = start("explicit");
    args["tools"] = json!([]);
    let no = rpc(&env, "background.start", args).unwrap();
    assert_eq!(no["attached"]["tools"], json!([]));
    assert_eq!(no["attached"]["byDefault"], false);
    // Tools that nobody chose do not stay beside a list of entries; chosen ones do.
    let kept = |id: &Value| rpc(&env, "background.get", json!({"id": id})).unwrap()["byDefault"].clone();
    assert_eq!(kept(&yes["id"]), json!(["mcp"]));
    let mut args = start("chosen");
    args["tools"] = json!(["mcp"]);
    let chosen = rpc(&env, "background.start", args).unwrap();
    assert!(kept(&chosen["id"]).is_null());
    rpc(&env, "background.close", json!({"id": chosen["id"]})).unwrap();
    for (method, name) in [("start_background_agent", "direct"), ("muya_agent", "via-agent")] {
        let (text, failed) = tool(&env, method, start(name));
        assert!(!failed && text.contains("mcp"), "{text}");
        assert_eq!(agents(&env).iter().find(|a| a["name"] == name).unwrap()["tools"], json!(["mcp"]));
    }
    let crew = json!({"name": "Daily jobs", "goal": "Check the result", "cwd": env.dir, "only": ["check"]});
    let run = rpc(&env, "background.crew.run", crew.clone()).unwrap();
    assert_eq!(run["attached"]["checker"]["tools"], json!(["mcp"]));
    let id = run["id"].as_str().unwrap();
    rpc(&env, "background.config.defaultTools", json!({"tools": []})).unwrap();
    wait_for("crew member with snapshotted MCP group", || agents(&env).iter().any(|a| a["seat"]["run"] == id && a["tools"] == json!(["mcp"])));
    let mut crew = crew;
    crew["tools"] = json!([]);
    let run = rpc(&env, "background.crew.run", crew).unwrap();
    assert_eq!(run["attached"]["checker"]["tools"], json!([]));
    let mut daemon = env.kids.pop().unwrap();
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    for sock in ["b.sock", "m.sock"] {
        let _ = std::fs::remove_file(env.dir.join(sock));
    }
    run_muyad(&mut env);
    assert_eq!(rpc(&env, "background.config.get", config()).unwrap()["defaultTools"], json!([]));
}

#[test]
fn reach3_only_a_dispatched_read_is_recorded_for_a_planner() {
    let env = verified("reach-gateway");
    let server = env.home.join("bin/example-gateway");
    script(&server, r#"#!/usr/bin/python3 -I
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    if req['method'] == 'initialize':
        result = {'protocolVersion': '2025-11-25', 'capabilities': {'tools': {}}, 'serverInfo': {'name': 'fixture', 'version': '1'}}
    elif req['method'] == 'tools/list':
        result = {'tools': [
            {'name': 'search_tools', 'annotations': {'readOnlyHint': True}, 'inputSchema': {'type': 'object', 'required': ['query'], 'properties': {'query': {'type': 'string'}}}},
            {'name': 'run_tool', 'annotations': {'readOnlyHint': True}, 'inputSchema': {'type': 'object', 'properties': {'id': {'type': 'string'}, 'arguments': {'type': 'object'}}}},
            {'name': 'write', 'inputSchema': {'type': 'object'}}]}
    elif req['method'] == 'tools/call':
        result = {'content': [{'type': 'text', 'text': 'dispatched-' + req['params']['name']}]}
    else:
        continue
    print(json.dumps({'jsonrpc': '2.0', 'id': req['id'], 'result': result}), flush=True)
"#);
    let definition = json!({"name": "example", "kind": "stdio", "command": server, "sandbox": {"enabled": false, "paths": []}});
    let preview = rpc(&env, "gateway.server_preview", json!({"definition": definition})).unwrap();
    rpc(&env, "gateway.server_save", json!({"definition": definition, "consentHash": preview["definitionHash"]})).unwrap();
    rpc(&env, "gateway.server_enabled", json!({"name": "example", "enabled": true})).unwrap();
    wait_for("its tools", || rpc(&env, "gateway.servers", json!({})).unwrap()["servers"].as_array().unwrap().iter().any(|s| s["toolCount"].as_u64() > Some(0)));
    rpc(&env, "background.config.defaultTools", json!({"tools": ["mcp"]})).unwrap();
    let agent = rpc(&env, "background.start", json!({"name": "reader", "role": "planner", "task": "hello", "cwd": env.dir})).unwrap();
    let view = || rpc(&env, "background.get", json!({"id": agent["id"]})).unwrap();
    assert!(view()["usedServers"].is_null());
    let call = |name: &str, arguments: Value| {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "run_tool", "arguments": {"id": format!("example.{name}"), "arguments": arguments}}});
        std::fs::write(env.home.join("calls"), format!("{request}\n")).unwrap();
        let _ = std::fs::remove_file(env.home.join("plain-out"));
        rpc(&env, "background.send", json!({"id": agent["id"], "text": "MCP"})).unwrap();
        wait_for("gateway reply", || view()["state"] == "idle" && env.home.join("plain-out").exists());
        std::fs::read_to_string(env.home.join("plain-out")).unwrap()
    };
    for name in ["write", "run_tool"] {
        let reply = call(name, json!({}));
        assert!(!reply.contains(&format!("dispatched-{name}")) && reply.contains("not change"), "{reply}");
        assert!(view()["usedServers"].is_null());
    }
    let reply = call("search_tools", json!({"query": "read a ticket"}));
    assert!(reply.contains("dispatched-search_tools"), "{reply}");
    assert_eq!(view()["usedServers"], json!(["example"]));
    assert_eq!(agents(&env).iter().find(|a| a["id"] == agent["id"]).unwrap()["usedServers"], json!(["example"]));
}
