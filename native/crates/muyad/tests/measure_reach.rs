//! What it costs an agent to reach a system behind a nested gateway (docs/prd-agent-reach.md): calls, tokens and whether the answer is right.
//! It uses the real `claude` with the operator's sign-in, so it runs only by hand. `MUYA_MEASURE_BIN` names a folder with the
//! binaries of another checkout, to compare with; `MUYA_MEASURE_SEARCH_INSIDE=1` switches the search inside the gateway on.

use muya_proto::{Control, Decoder, Frame, Role};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn bin(name: &str) -> PathBuf {
    std::env::var_os("MUYA_MEASURE_BIN").map(PathBuf::from).unwrap_or_else(|| Path::new(env!("CARGO_BIN_EXE_muyad")).parent().unwrap().into()).join(name)
}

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

fn run_muyad(env: &mut Env) {
    let p = env.dir.join("p.sock");
    let muyad = Command::new(bin("muyad"))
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

fn start(tag: &str) -> Env {
    let dir = PathBuf::from(format!("/tmp/muya-measure-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    for d in [home.join("bin"), home.join(".claude"), dir.join("state"), dir.join("work")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::set_permissions(dir.join("state"), std::fs::Permissions::from_mode(0o700)).unwrap();
    let ptyd = Command::new(bin("muya-ptyd")).env("MUYA_PTYD_EXIT_WITH_PARENT", "1").arg("--socket").arg(dir.join("p.sock")).spawn().unwrap();
    let mut env = Env { dir, home, kids: vec![ptyd] };
    let p = env.dir.join("p.sock");
    wait_for("ptyd", || p.exists());
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|d| d.join("claude")).find(|p| p.is_file()).expect("claude on PATH");
    // Only the agent itself sees the real home folder, for the sign-in. Its Muya sidecar must not: it would show the operator's own servers.
    let sessions = json!([{"sessionId": "sess-S", "pid": std::process::id(), "kind": "interactive", "cwd": "/tmp", "status": "idle"}]);
    script(&env.home.join("bin/claude"), &format!(r#"#!/usr/bin/python3 -I
import json, os, pwd, sys
a = sys.argv[1:]
if a[:1] == ["agents"]:
    print({sessions:?})
    sys.exit()
if "--mcp-config" in a:
    i = a.index("--mcp-config") + 1
    c = json.loads(a[i]) if a[i].lstrip().startswith("{{") else json.load(open(a[i]))
    for s in c["mcpServers"].values():
        s.setdefault("env", {{}})["HOME"] = {home:?}
    a[i] = json.dumps(c)
os.environ.update(HOME={real_home:?}, USER=pwd.getpwuid(os.getuid()).pw_name)
os.execv({real:?}, [{real:?}] + a)
"#, sessions = sessions.to_string(), home = env.home, real_home = std::env::var("HOME").unwrap(), real = real));
    script(&env.home.join("bin/opencode"), "#!/bin/sh\necho '[]'\n");
    run_muyad(&mut env);
    env
}

#[test]
#[ignore = "uses the real claude and its sign-in"]
fn live_reaching_a_system_behind_a_nested_gateway() {
    let env = start("nested");
    let gateway = env.dir.join("nested_gateway.py");
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/nested_gateway.py"), &gateway).unwrap();
    for (name, args) in [("hub", vec![]), ("calendar", vec!["plain"])] {
        let mut all = vec![json!("-I"), json!(gateway)];
        all.extend(args.into_iter().map(|a: &str| json!(a)));
        // Without the sandbox: it would hide the script from Python.
        let definition = json!({"name": name, "kind": "stdio", "command": "/usr/bin/python3", "args": all, "envRefs": [], "sandbox": {"enabled": false, "paths": []}});
        let preview = rpc(&env, "gateway.server_preview", json!({"definition": definition})).unwrap();
        let saved = rpc(&env, "gateway.server_save", json!({"definition": definition, "consentHash": preview["definitionHash"]})).unwrap();
        assert!(saved["discoveryWarning"].is_null(), "{saved}");
        rpc(&env, "gateway.server_enabled", json!({"name": name, "enabled": true})).unwrap();
        wait_for("its tools", || rpc(&env, "gateway.servers", json!({})).unwrap()["servers"].as_array().unwrap().iter().any(|s| s["definition"]["name"] == name && s["toolCount"].as_u64() > Some(0)));
    }
    if std::env::var_os("MUYA_MEASURE_SEARCH_INSIDE").is_some() {
        rpc(&env, "gateway.server_search_inside", json!({"name": "hub", "on": true})).unwrap();
    }
    let model = std::env::var("MUYA_MEASURE_MODEL").unwrap_or("haiku".into());
    for run in 1..=std::env::var("MUYA_MEASURE_RUNS").ok().and_then(|n| n.parse().ok()).unwrap_or(3) {
        let name = format!("ask{run}");
        let lines = || std::fs::read_dir(env.home.join(".claude/muya-audit")).into_iter().flatten().flatten().map(|f| std::fs::read_to_string(f.path()).unwrap()).collect::<String>();
        let before = lines().lines().count();
        let r = raw(&env, json!({"op": "start_background_agent", "name": name, "engine": "claude", "model": model, "cwd": env.dir.join("work"), "tools": ["mcp"],
            "task": "Read only, change nothing: in our issue tracker, what is the status of issue HARBOR-58 and who is it assigned to? Answer in one line."}));
        assert_eq!(r["ok"], true, "{r}");
        let end = Instant::now() + Duration::from_secs(240);
        let agent = loop {
            let a = raw(&env, json!({"op": "read_background_agents", "target": name, "waitSeconds": 30}))["agent"].clone();
            if !["starting", "working"].contains(&a["state"].as_str().unwrap_or("")) || Instant::now() > end {
                break a;
            }
        };
        std::thread::sleep(Duration::from_millis(500));
        let reply = agent["lastReply"].as_str().unwrap_or("").to_string();
        let calls: Vec<String> = lines().lines().skip(before).filter_map(|l| serde_json::from_str::<Value>(l).ok()).map(|v| if std::env::var_os("MUYA_MEASURE_RAW").is_some() { v.to_string() } else { format!("{} {}.{}", v["via"].as_str().unwrap_or_default(), v["server"].as_str().unwrap_or_default(), v["tool"].as_str().unwrap_or_default()) }).collect();
        println!("RUN {}", json!({"run": run, "state": agent["state"], "right": reply.contains("Blocked") && reply.contains("Mira Vance"), "calls": calls.len(), "tools": calls, "tokens": agent["tokens"], "reply": reply.chars().take(200).collect::<String>()}));
    }
}
