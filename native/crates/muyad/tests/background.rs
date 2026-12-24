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
    *ASK*) echo '{"type":"control_request","request_id":"p1","request":{"subtype":"can_use_tool","tool_name":"Bash","description":"touch x","input":{}}}';;
    *LONG*) ;;
    *MCP*) SIDECAR --agent < "$HOME/calls" > "$HOME/agent-out"; SIDECAR < "$HOME/calls" > "$HOME/plain-out"; result "resumed=$resumed mcp=$mcp";;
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

    // Without any: the engine is not even told about the server, and going around its list does not help.
    let (t, err) = begin("one", json!({}));
    assert!(!err, "{t}");
    assert!(done("one").contains("mcp=none"));
    let (names, own, plain) = from_inside(&env);
    assert!(names.is_empty() && own.iter().all(refused), "{names:?} {own:?}");
    assert!(refused(&plain[0]) && refused(&plain[1]), "{plain:?}");

    // Attached later: it is opened again with its conversation.
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "one", "text": "MCP", "tools": ["schedules"]}));
    assert!(!err, "{t}");
    let t = done("one");
    assert!(t.contains("resumed=yes mcp=muya") && t.contains(r#""tools":["schedules"]"#), "{t}");
    let (names, own, plain) = from_inside(&env);
    assert_eq!(names.len(), 7, "{names:?}");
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
    assert_eq!(from_inside(&env).0, ["list_sessions", "read_session", "list_secrets", "list_terminals"]);
    for (tools, why) in [(json!(["open_terminal"]), "must not change"), (json!(["start_background_agent"]), "cannot be attached"), (json!(["everything"]), "ssh, secrets, mcp, skills")] {
        let (t, err) = begin("four", json!({"tools": tools, "role": "planner"}));
        assert!(err && t.contains(why), "{t}");
    }
    // Not while it works.
    let (t, err) = tool(&env, "start_background_agent", json!({"name": "busy", "task": "LONG", "cwd": env.dir}));
    assert!(!err, "{t}");
    let (t, err) = tool(&env, "send_to_background_agent", json!({"target": "busy", "text": "x", "tools": ["ssh"]}));
    assert!(err && t.contains("still working"), "{t}");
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
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|d| d.join("claude")).find(|p| p.is_file()).expect("claude on PATH");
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
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|d| d.join("claude")).find(|p| p.is_file()).expect("claude on PATH");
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
