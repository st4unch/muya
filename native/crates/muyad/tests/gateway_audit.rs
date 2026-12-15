//! The broker side of the MCP gateway (docs/prd-mcp-gateway.md AC-31..AC-34, AC-37): `gw.record` against a real
//! muyad in a throwaway HOME, with a stand-in `claude` on PATH. The session list the stand-in prints decides
//! whether the broker can verify a caller.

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

/// `sessions` is the JSON the stand-in `claude agents --json` prints.
fn start(tag: &str, sessions: &str) -> Env {
    let dir = PathBuf::from(format!("/tmp/muya-gw-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let home = dir.join("home");
    std::fs::create_dir_all(home.join("bin")).unwrap();
    let ptyd = Command::new(Path::new(env!("CARGO_BIN_EXE_muyad")).with_file_name("muya-ptyd"))
        .env("MUYA_PTYD_EXIT_WITH_PARENT", "1")
        .arg("--socket")
        .arg(dir.join("p.sock"))
        .spawn()
        .expect("cargo build --workspace first");
    let mut env = Env { dir, home, kids: vec![ptyd] };
    let p = env.dir.join("p.sock");
    wait_for("ptyd", || p.exists());
    let claude = env.home.join("bin/claude");
    std::fs::write(&claude, format!("#!/bin/sh\necho '{sessions}'\n")).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    // A stand-in opencode too: the daemon also tries the host's fixed install paths, and a real opencode can
    // take 20 s to fail under a throwaway HOME (longer than these tests wait for an answer).
    let opencode = env.home.join("bin/opencode");
    std::fs::write(&opencode, "#!/bin/sh\necho '[]'\n").unwrap();
    std::fs::set_permissions(&opencode, std::fs::Permissions::from_mode(0o755)).unwrap();
    let muyad = Command::new(env!("CARGO_BIN_EXE_muyad"))
        .env_clear()
        .env("HOME", &env.home)
        .env("PATH", format!("{}:/usr/bin:/bin", env.home.join("bin").display()))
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
    wait_for("muyad + broker sockets", || m.exists() && UnixStream::connect(&b).is_ok());
    env
}

fn connect(p: &Path) -> UnixStream {
    let s = UnixStream::connect(p).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    s
}

/// One request line, the raw answer line.
fn raw(env: &Env, line: &str) -> String {
    let mut s = connect(&env.dir.join("b.sock"));
    writeln!(s, "{line}").unwrap();
    let mut out = String::new();
    BufReader::new(s).read_line(&mut out).unwrap();
    out.trim_end().to_string()
}

fn record(extra: Value) -> String {
    let mut r = json!({"op":"gw.record","id":"muya.list_sessions","via":"run_tool","client":"claude","outcome":"ok",
        "durationMs":3,"argsSummary":{},"unknownArgCount":0,"schemaMismatch":[]});
    for (k, v) in extra.as_object().unwrap() {
        r[k] = v.clone();
    }
    r.to_string()
}

fn audit_lines(env: &Env) -> Vec<Value> {
    let dir = env.home.join(".claude/muya-audit");
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(&dir) else { return out };
    let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    files.sort();
    for f in files {
        for l in std::fs::read_to_string(f).unwrap().lines() {
            out.push(serde_json::from_str(l).expect("each audit line is one JSON object"));
        }
    }
    out
}

/// The muyad RPC channel, only to switch the debug log on.
fn rpc(env: &Env, method: &str, params: Value) {
    let mut s = connect(&env.dir.join("m.sock"));
    s.write_all(&Frame::Control(muya_proto::hello(Role::App, "gw-test")).encode()).unwrap();
    let mut dec = Decoder::default();
    let mut sent = false;
    loop {
        while let Some(f) = dec.next_frame().unwrap() {
            match f {
                Frame::Control(Control::Welcome { .. }) if !sent => {
                    sent = true;
                    let c = Control::Rpc { req: 1, method: method.into(), params: params.to_string() };
                    s.write_all(&Frame::Control(c).encode()).unwrap();
                }
                Frame::Control(Control::RpcReply { ok, result, .. }) => {
                    assert!(ok, "{result}");
                    return;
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

#[test]
fn record_writes_one_line_even_when_the_ssh_config_is_unparsable() {
    let env = start("rec", "[]");
    std::fs::create_dir_all(env.home.join(".claude")).unwrap();
    std::fs::write(env.home.join(".claude/muya-ssh-config.json"), "{ not json").unwrap();
    // The config really is broken: an op that needs it fails.
    let list = raw(&env, r#"{"op":"list_servers"}"#);
    assert!(list.contains("\"ok\":false"), "{list}");
    let ans = raw(&env, &record(json!({})));
    assert!(ans.contains("\"ok\":true"), "{ans}");
    assert_eq!(audit_lines(&env).len(), 1);

    let hook = json!({"op":"gw.hook_record","client":"claude","server":"fixture","tool":"inspect"});
    assert_eq!(raw(&env, &hook.to_string()), r#"{"ok":true,"recorded":false}"#);

    // Reserved and unknown gw ops, with the config broken: the unknown-op line, byte-equal but for the op to what
    // `nope` gets from the same broker once the config parses.
    let broken: Vec<String> = ["gw.import", "gw.config", "gw.nope"].iter().map(|op| raw(&env, &json!({"op": op}).to_string())).collect();
    std::fs::write(env.home.join(".claude/muya-ssh-config.json"), r#"{"servers":[]}"#).unwrap();
    let plain = raw(&env, r#"{"op":"nope"}"#);
    assert_eq!(plain, r#"{"ok":false,"error":"unknown op 'nope'"}"#);
    for (op, with_broken_config) in ["gw.import", "gw.config", "gw.nope"].iter().zip(&broken) {
        let expect = plain.replace("'nope'", &format!("'{op}'"));
        assert_eq!(with_broken_config, &expect, "{op} (config unparsable)");
        assert_eq!(raw(&env, &json!({"op": op}).to_string()), expect, "{op} (config parsable)");
    }
    assert_eq!(raw(&env, &hook.to_string()), r#"{"ok":true,"recorded":false}"#);
    assert_eq!(audit_lines(&env).len(), 1, "an unknown op or unapproved hook writes no record");
}

#[test]
fn audit_line_shape_modes_and_sanitizing() {
    let env = start("shape", "[]");
    let ans = raw(&env, &record(json!({})));
    assert!(ans.contains("\"ok\":true") && ans.contains("\"recorded\":true"), "{ans}");
    let lines = audit_lines(&env);
    assert_eq!(lines.len(), 1);
    let l = &lines[0];
    let keys: Vec<&str> = l.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["v", "ts", "session", "sessionVerified", "client", "server", "tool", "via", "decision", "outcome", "durationMs", "argsSummary", "unknownArgCount", "schemaMismatch"]);
    assert_eq!((l["v"].clone(), l["decision"].clone(), l["tool"].clone()), (json!(1), json!("allow"), json!("list_sessions")));
    let day = l["ts"].as_str().unwrap()[..10].to_string();
    let dir = env.home.join(".claude/muya-audit");
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&dir.join(format!("{day}.jsonl"))), 0o600);
    assert!(l["ts"].as_str().unwrap().ends_with('Z'));

    // The hand-written line of AC-33: nothing of it survives but the whitelist.
    let hand = record(json!({
        "argsSummary": {"k": {"type":"string","len":3,"value":"SENTINEL-7f3a9c"}, "bad key!": {"type":"string"}},
        "unknownArgCount": "SENTINEL-7f3a9c", "schemaMismatch": ["alias","bad key!",5,{"v":"SENTINEL-7f3a9c"}], "extraField": "SENTINEL-7f3a9c"
    }));
    assert!(raw(&env, &hand).contains("\"ok\":true"));
    let text = std::fs::read_to_string(dir.join(format!("{day}.jsonl"))).unwrap();
    let last = text.lines().last().unwrap();
    assert!(!last.contains("SENTINEL") && !last.contains("bad key") && !last.contains("extraField"), "{last}");
    let v: Value = serde_json::from_str(last).unwrap();
    assert_eq!((v["unknownArgCount"].clone(), v["schemaMismatch"].clone()), (json!(0), json!(["alias"])));
    // schemaMismatch absent, or not an array: [].
    for body in [json!({}), json!({"schemaMismatch": "SENTINEL-7f3a9c"})] {
        let mut r: Value = serde_json::from_str(&record(body.clone())).unwrap();
        if body.as_object().unwrap().is_empty() {
            r.as_object_mut().unwrap().remove("schemaMismatch");
        }
        raw(&env, &r.to_string());
        let l: Value = serde_json::from_str(std::fs::read_to_string(dir.join(format!("{day}.jsonl"))).unwrap().lines().last().unwrap()).unwrap();
        assert_eq!(l["schemaMismatch"], json!([]));
    }
}

#[test]
fn session_is_stamped_by_the_broker_only_when_verified() {
    // Verified: the stand-in lists session S with this test process as its pid; this process subscribes as S and
    // sends the record on a second connection while the subscription is open.
    let sessions = format!("[{{\"sessionId\":\"sess-S\",\"pid\":{},\"kind\":\"interactive\",\"cwd\":\"/tmp\",\"status\":\"idle\"}}]", std::process::id());
    let env = start("ver", &sessions);
    let mut sub = connect(&env.dir.join("b.sock"));
    writeln!(sub, "{}", json!({"op":"subscribe","sessionId":"sess-S"})).unwrap();
    let mut ack = String::new();
    BufReader::new(sub.try_clone().unwrap()).read_line(&mut ack).unwrap();
    assert!(ack.contains("\"ok\":true"), "{ack}");
    assert!(raw(&env, &record(json!({"session": "forged"}))).contains("\"ok\":true"));
    let l = &audit_lines(&env)[0];
    assert_eq!((l["session"].clone(), l["sessionVerified"].clone()), (json!("sess-S"), json!(true)));
    drop(sub);

    // Unverified: the stand-in lists nothing, so neither a bare record nor one after a subscribe claim is bound.
    let env = start("unv", "[]");
    assert!(raw(&env, &record(json!({}))).contains("\"ok\":true"));
    let mut sub = connect(&env.dir.join("b.sock"));
    writeln!(sub, "{}", json!({"op":"subscribe","sessionId":"sess-S"})).unwrap();
    let mut ack = String::new();
    let _ = BufReader::new(sub.try_clone().unwrap()).read_line(&mut ack);
    assert!(raw(&env, &record(json!({}))).contains("\"ok\":true"));
    let lines = audit_lines(&env);
    assert_eq!(lines.len(), 2);
    for l in lines {
        assert_eq!((l["session"].clone(), l["sessionVerified"].clone()), (json!(""), json!(false)));
    }
}

#[test]
fn an_unwritable_audit_directory_is_recorded_false_and_logged_once() {
    let env = start("bad", "[]");
    let log = env.home.join("gw-debug.log");
    rpc(&env, "debug_log.set", json!({"enabled": true, "path": log.to_str().unwrap()}));
    std::fs::create_dir_all(env.home.join(".claude")).unwrap();
    std::fs::write(env.home.join(".claude/muya-audit"), "a regular file").unwrap();
    for _ in 0..3 {
        let ans = raw(&env, &record(json!({})));
        assert!(ans.contains("\"ok\":true") && ans.contains("\"recorded\":false"), "{ans}");
    }
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(text.lines().filter(|l| l.contains("] [gateway]")).count(), 1, "{text}");
}

// ---- the native sidecar against this real broker (AC-33, AC-35, AC-51 tail) ----------------------------------

/// The sidecar of THIS checkout, built once into a target directory of its own (the recipe of broker.rs).
fn sidecar() -> PathBuf {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BUILT
        .get_or_init(|| {
            let native = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let target = native.join("target/sidecar-test");
            let out = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
                .args(["build", "--locked", "-p", "muya-mcp", "--bin", "muya-ssh-mcp", "--target-dir"])
                .arg(&target)
                .env("CARGO_INCREMENTAL", "0")
                .current_dir(&native)
                .output()
                .expect("could not run cargo to build the sidecar");
            assert!(out.status.success(), "building the sidecar failed:\n{}", String::from_utf8_lossy(&out.stderr));
            target.join("debug/muya-ssh-mcp")
        })
        .clone()
}

/// Run the sidecar against `env`'s broker with stdin held open; `calls` are (tool, arguments); returns once
/// `want` audit lines exist (bounded), with the lines.
fn drive(env: &Env, calls: &[(&str, Value)], want: usize) -> Vec<Value> {
    let mut child = Command::new(sidecar())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &env.home)
        .env("MUYA_SSH_BROKER_SOCK", env.dir.join("b.sock"))
        .current_dir(&env.dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut send = |id: u64, method: &str, params: Value| {
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).unwrap();
        let mut l = String::new();
        out.read_line(&mut l).unwrap();
    };
    send(1, "initialize", json!({"protocolVersion":"2025-11-25","clientInfo":{"name":"codex-cli","version":"1"}}));
    for (i, (name, args)) in calls.iter().enumerate() {
        send(2 + i as u64, "tools/call", json!({"name": name, "arguments": args}));
    }
    wait_for("audit lines", || audit_lines(env).len() >= want);
    std::thread::sleep(Duration::from_millis(300));
    drop(stdin);
    let _ = child.wait();
    audit_lines(env)
}

#[test]
fn sidecar_audit_holds_no_value_and_direct_calls_write_nothing() {
    let env = start("sc", "[]");
    let s = "SENTINEL-7f3a9c";
    let calls = [
        ("run_tool", json!({"id":"muya.ssh_run","arguments":{"alias":s,"command":format!("echo {s}")}})),
        ("search_tools", json!({"query": s})),
        ("describe_tool", json!({"id": format!("muya.{s}")})),
        ("run_tool", json!({"id": format!("muya.{s}")})),
        ("run_tool", json!({"id":"muya.ssh_list_servers"})),
        ("run_tool", json!({"id":"muya.get_secret","arguments":{"name":"absent"}})),
    ];
    let lines = drive(&env, &calls, 6);
    assert_eq!(lines.len(), 6, "{lines:?}");
    let raw_files: String = std::fs::read_dir(env.home.join(".claude/muya-audit")).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap()).collect();
    assert!(!raw_files.contains(s), "the sentinel reached the audit directory");
    let keys = |l: &Value| l["argsSummary"].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&lines[0]), ["alias", "command"]);
    assert_eq!(lines[0]["tool"], "ssh_run");
    assert_eq!(keys(&lines[1]), ["query"]);
    assert_eq!((lines[2]["tool"].clone(), lines[3]["tool"].clone()), (json!(""), json!("")));
    assert_eq!(lines[4]["tool"], "ssh_list_servers");
    assert_eq!((lines[4]["outcome"].clone(), lines[5]["tool"].clone(), lines[5]["outcome"].clone()), (json!("ok"), json!("get_secret"), json!("tool_error")));
    assert!(lines.iter().all(|l| l["client"] == "codex" && l["sessionVerified"].is_boolean()));

    // Ten direct calls produce no line at all.
    let env = start("sc2", "[]");
    let direct: Vec<(&str, Value)> = (0..10).map(|_| ("ssh_list_servers", json!({}))).collect();
    let none = drive(&env, &[direct, vec![("search_tools", json!({"query":"ssh"}))]].concat(), 1);
    assert_eq!(none.len(), 1, "ten direct calls and one meta-tool call: {none:?}");
    assert_eq!(none[0]["via"], "search_tools");
}
