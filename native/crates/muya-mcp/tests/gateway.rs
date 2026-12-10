//! Phase 2 of docs/prd-mcp-gateway.md: the catalog-backed list, the three meta-tools, the tool mode and the
//! connect path, driven through the real binary against a test-owned stub broker. The tests that need the
//! classic oracle (AC-16, AC-18) are `#[ignore]`d and run with `MUYA_CLASSIC_ORACLE` set.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const SIDECAR: &str = env!("CARGO_BIN_EXE_muya-ssh-mcp");
/// FNV-1a of the Phase 2 list (45 tools + three meta-tools); the Phase 1 value was 865da32e (progress file).
const PHASE_2_HASH: &str = "9b1dc852";
const LOCKED_MSG: &str = "password store is locked — ask the operator to unlock it in Muya's Password Store tab (Touch ID); it locks itself again after 15 minutes idle";

fn repo_file(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").join(rel)
}

fn app_version() -> String {
    let pkg: Value = serde_json::from_str(&std::fs::read_to_string(repo_file("package.json")).unwrap()).unwrap();
    pkg["version"].as_str().unwrap().to_string()
}

fn oracle() -> PathBuf {
    let p = std::env::var_os("MUYA_CLASSIC_ORACLE")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo_file("native/target/oracle/muya-ssh-mcp-base"));
    assert!(p.is_file(), "MUYA_CLASSIC_ORACLE: {} is not a file", p.display());
    p
}

/// A fresh empty directory per call.
fn work(tag: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!("gw{tag}{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("home/.claude")).unwrap();
    std::fs::create_dir_all(d.join("cwd")).unwrap();
    d
}

enum Stub {
    /// Answers by `op`; an op without a script gets `{"ok":false,"error":"no scripted reply"}`.
    Scripted(HashMap<String, Value>),
    /// Accepts and never answers.
    Silent,
}

struct Broker {
    sock: PathBuf,
    lines: Arc<Mutex<Vec<String>>>,
    conns: Arc<AtomicUsize>,
}

impl Broker {
    fn start(dir: &Path, stub: Stub) -> Broker {
        let sock = dir.join("b.sock");
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).expect("bind stub");
        let lines = Arc::new(Mutex::new(Vec::new()));
        let conns = Arc::new(AtomicUsize::new(0));
        let (l2, c2) = (lines.clone(), conns.clone());
        let stub = Arc::new(stub);
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for conn in listener.incoming() {
                let Ok(conn) = conn else { break };
                c2.fetch_add(1, Ordering::SeqCst);
                let (l3, stub) = (l2.clone(), stub.clone());
                let hold = conn.try_clone().unwrap();
                held.push(hold);
                std::thread::spawn(move || {
                    let mut r = BufReader::new(conn.try_clone().unwrap());
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let line = line.trim_end().to_string();
                    let op = serde_json::from_str::<Value>(&line).ok().and_then(|v| v["op"].as_str().map(str::to_string)).unwrap_or_default();
                    l3.lock().unwrap().push(line);
                    if let Stub::Scripted(map) = &*stub {
                        let reply = map.get(&op).cloned().unwrap_or_else(|| json!({"ok": false, "error": "no scripted reply"}));
                        let mut w = conn;
                        let _ = writeln!(w, "{reply}");
                    }
                });
            }
        });
        Broker { sock, lines, conns }
    }

    /// Request lines whose `op` is not `gw.record`.
    fn requests(&self) -> Vec<String> {
        self.lines.lock().unwrap().iter().filter(|l| !l.contains("\"op\":\"gw.record\"")).cloned().collect()
    }
}

fn script() -> Stub {
    let mut m = HashMap::new();
    m.insert("list_sessions".to_string(), json!({"ok": true, "sessions": [{"name": "a", "id": "i1", "status": "idle", "cwd": "/x"}]}));
    m.insert("list_servers".to_string(), json!({"ok": true, "servers": [{"alias": "web1", "host": "h", "username": "u"}]}));
    m.insert("bridge_peers".to_string(), json!({"ok": true}));
    m.insert("get_secret".to_string(), json!({"ok": true}));
    Stub::Scripted(m)
}

/// Run `bin` with `HOME`/cwd under `dir`, feed it the requests (ids 1..), and return the response lines.
fn session(bin: &Path, dir: &Path, sock: &Path, requests: &[Value]) -> Vec<String> {
    let mut child = Command::new(bin)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir.join("home"))
        .env("MUYA_SSH_BROKER_SOCK", sock)
        .current_dir(dir.join("cwd"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    {
        let mut si = child.stdin.take().unwrap();
        for r in requests {
            writeln!(si, "{r}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect()
}

fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn call(name: &str, args: Value) -> Value {
    rpc(1, "tools/call", json!({"name": name, "arguments": args}))
}

/// One request, one response line, against a fresh working directory and a fresh stub.
fn one(bin: &Path, stub: Stub, request: Value) -> (String, Vec<String>) {
    let dir = work("one");
    let b = Broker::start(&dir, stub);
    let out = session(bin, &dir, &b.sock, &[request]);
    (out.first().cloned().unwrap_or_default(), b.requests())
}

/// The `result` of a response line, serialized (the id is not part of it).
fn result_of(line: &str) -> String {
    let v: Value = serde_json::from_str(line).unwrap_or_else(|_| panic!("not JSON: {line}"));
    v.get("result").unwrap_or_else(|| panic!("no result in {line}")).to_string()
}

fn parsed(line: &str) -> Value {
    serde_json::from_str(line).unwrap()
}

fn sc(line: &str) -> Value {
    parsed(line)["result"]["structuredContent"].clone()
}

fn tools_list_line(dir: &Path) -> String {
    let b = Broker::start(dir, Stub::Silent);
    session(Path::new(SIDECAR), dir, &b.sock, &[rpc(2, "tools/list", json!({}))]).remove(0)
}

fn tool_names(line: &str) -> Vec<String> {
    parsed(line)["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
}

fn write_mode(dir: &Path, content: &str) {
    std::fs::write(dir.join("home/.claude/muya-app.json"), content).unwrap();
}

#[test]
fn full_list_is_the_golden_prefix_plus_three() {
    let dir = work("list");
    let line = tools_list_line(&dir);
    let golden = std::fs::read_to_string(repo_file("native/crates/muya-tool-catalog/tests/golden/tools-list-45.json")).unwrap();
    let golden = golden.strip_suffix('\n').unwrap();
    let prefix = golden.strip_suffix("]}}").expect("golden ends with the closing of its tools array");
    assert!(line.starts_with(prefix), "the first 45 tools are not the golden's bytes");
    assert!(line[prefix.len()..].starts_with(",{\"name\":\"search_tools\""));
    let names = tool_names(&line);
    assert_eq!(names.len(), 48);
    assert_eq!(names[45..], ["search_tools", "describe_tool", "run_tool"]);
    let snap = std::fs::read_to_string(repo_file("native/crates/muya-core/tests/snapshots/tools-list.json")).unwrap();
    assert_eq!(snap.strip_suffix('\n').unwrap(), line, "the regenerated snapshot is the line");
    for t in parsed(&line)["result"]["tools"].as_array().unwrap() {
        assert!(t.get("annotations").is_none(), "{}", t["name"]);
    }
}

#[test]
fn meta_tool_stray_key_is_ignored() {
    // Schemas first: none of the three carries additionalProperties.
    let dir = work("stray");
    let list = parsed(&tools_list_line(&dir));
    for t in list["result"]["tools"].as_array().unwrap().iter().skip(45) {
        assert!(t["inputSchema"].get("additionalProperties").is_none(), "{}", t["name"]);
    }
    let direct = |name: &str, args: Value| one(Path::new(SIDECAR), script(), call(name, args));
    let (d_ls, d_req) = direct("list_sessions", json!({}));
    for args in [json!({"id": "muya.list_sessions", "arguments": {}, "zz": 1}), json!({"id": "muya.list_sessions", "args": {}})] {
        let (r, req) = one(Path::new(SIDECAR), script(), call("run_tool", args));
        assert_eq!(result_of(&r), result_of(&d_ls));
        assert_eq!(req, d_req);
        assert!(!r.contains("has no argument"));
    }
    let (d_run, _) = direct("ssh_run", json!({}));
    let (r, _) = one(Path::new(SIDECAR), script(), call("run_tool", json!({"id": "muya.ssh_run", "args": {"alias": "a"}})));
    assert_eq!(result_of(&r), result_of(&d_run));
    assert!(r.contains("missing required argument 'alias'") && !r.contains("has no argument"));
    let plain = |name: &str, a: Value, b: Value| {
        let (x, _) = one(Path::new(SIDECAR), script(), call(name, a));
        let (y, _) = one(Path::new(SIDECAR), script(), call(name, b));
        assert_eq!(result_of(&x), result_of(&y));
        assert!(!x.contains("has no argument"));
    };
    plain("search_tools", json!({"query": "ssh", "zz": 1}), json!({"query": "ssh"}));
    plain("describe_tool", json!({"id": "muya.ssh_run", "zz": 1}), json!({"id": "muya.ssh_run"}));
    for bad in [json!({}), json!({"id": 5})] {
        let (r, _) = one(Path::new(SIDECAR), script(), call("run_tool", bad));
        assert_eq!(sc(&r)["error"]["kind"], "invalid_arguments");
    }
}

#[test]
fn version_is_the_phase_2_hash_in_every_prefs_state() {
    let states: [Option<&str>; 5] = [None, Some("{}"), Some(r#"{"mcpToolMode":"full"}"#), Some(r#"{"mcpToolMode":"compact"}"#), Some("not json {")];
    let want = format!("{}+tools-{PHASE_2_HASH}", app_version());
    for st in states {
        let dir = work("ver");
        if let Some(s) = st {
            write_mode(&dir, s);
        }
        let b = Broker::start(&dir, Stub::Silent);
        let init = session(Path::new(SIDECAR), &dir, &b.sock, &[rpc(1, "initialize", json!({"protocolVersion": "2025-11-25"}))]).remove(0);
        assert_eq!(parsed(&init)["result"]["serverInfo"]["version"], want.as_str(), "{st:?}");
        let out = Command::new(SIDECAR).arg("--version").env_clear().env("HOME", dir.join("home")).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim_end(), format!("muya-mcp {want}"), "{st:?}");
    }
}

fn search(q: Value) -> Value {
    let (r, _) = one(Path::new(SIDECAR), Stub::Silent, call("search_tools", q));
    parsed(&r)["result"].clone()
}

#[test]
fn search_tools_edges() {
    for q in ["", "   ", "!!!"] {
        let r = search(json!({"query": q}));
        assert_ne!(r["isError"], json!(true), "{q:?}");
        assert_eq!(r["structuredContent"]["hits"], json!([]));
    }
    let r = search(json!({}));
    assert_eq!((r["isError"].clone(), r["structuredContent"]["error"]["kind"].clone()), (json!(true), json!("invalid_arguments")));
    let n = |a: Value| search(a)["structuredContent"]["hits"].as_array().unwrap().len();
    assert_eq!(n(json!({"query": "ssh"})), 5);
    assert_eq!(n(json!({"query": "ssh", "limit": 3})), 3);
    assert_eq!(n(json!({"query": "ssh", "limit": 0})), 1);
    assert_eq!(n(json!({"query": "ssh", "limit": 50})), 10);
    let r = search(json!({"query": "ssh", "limit": "x"}));
    assert_eq!(r["structuredContent"]["error"]["kind"], "invalid_arguments");
    let r = search(json!({"query": "ssh ".repeat(1250)}));
    assert_ne!(r["isError"], json!(true));
}

#[test]
fn search_hits_are_catalog_entries() {
    let dir = work("hits");
    let list = parsed(&tools_list_line(&dir));
    let desc: HashMap<String, String> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["name"].as_str().unwrap().to_string(), t["description"].as_str().unwrap().to_string()))
        .collect();
    let r = search(json!({"query": "ssh", "limit": 10}));
    let hits = r["structuredContent"]["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 10);
    for (n, h) in hits.iter().enumerate() {
        let id = h["id"].as_str().unwrap();
        assert!(id.starts_with("muya.") && h["server"] == "muya");
        let name = id.strip_prefix("muya.").unwrap();
        assert!(!["search_tools", "describe_tool", "run_tool"].contains(&name));
        assert_eq!(h["description"].as_str().unwrap(), desc[name]);
        assert_eq!(h.get("inputSchema").is_some(), n < 3, "inputSchema on hit {n}");
    }
    let text = r["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("1. muya.") && text.lines().count() == 10);
    assert!(search(json!({"query": "zzzzqqq"}))["content"][0]["text"] == "No matching tools.");
    let short = search(json!({"query": "usage limits", "limit": 1}));
    assert!(short["content"][0]["text"].as_str().unwrap().starts_with("1. muya.usage [read-only] - "));
}

#[test]
fn describe_tool_cases() {
    let dir = work("desc");
    let list = parsed(&tools_list_line(&dir));
    let ssh_run = list["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "ssh_run").unwrap().clone();
    let d = |id: &str| parsed(&one(Path::new(SIDECAR), Stub::Silent, call("describe_tool", json!({"id": id}))).0)["result"].clone();
    let r = d("muya.ssh_run");
    assert_eq!(r["structuredContent"]["tool"]["inputSchema"], ssh_run["inputSchema"]);
    assert_eq!(r["structuredContent"]["tool"]["id"], "muya.ssh_run");
    let r = d("muya.nope");
    let e = &r["structuredContent"]["error"];
    assert_eq!((r["isError"].clone(), e["kind"].clone()), (json!(true), json!("not_found")));
    let sug: Vec<String> = e["suggestions"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    assert_eq!(sug.len(), 3);
    let names: Vec<String> = list["result"]["tools"].as_array().unwrap().iter().map(|t| format!("muya.{}", t["name"].as_str().unwrap())).collect();
    assert!(sug.iter().all(|s| names.contains(s)) && !sug.iter().any(|s| s.contains("_tool")));
    let r = d("ssh_run");
    assert_eq!(r["structuredContent"]["error"]["kind"], "not_found");
    assert!(r["structuredContent"]["error"]["suggestions"].as_array().unwrap().contains(&json!("muya.ssh_run")));
    assert_eq!(d("github.create_issue")["structuredContent"]["error"]["kind"], "server_unavailable");
    assert_eq!(d("muya.run_tool")["structuredContent"]["error"]["kind"], "not_found");
}

fn run_vs_direct(tool: &str, args: Value) {
    let (direct, d_req) = one(Path::new(SIDECAR), script(), call(tool, args.clone()));
    let (via, v_req) = one(Path::new(SIDECAR), script(), call("run_tool", json!({"id": format!("muya.{tool}"), "arguments": args})));
    assert_eq!(result_of(&via), result_of(&direct), "{tool}");
    assert_eq!(v_req, d_req, "{tool}");
}

#[test]
fn run_tool_equals_the_direct_call() {
    for (t, a) in [("list_sessions", json!({})), ("ssh_list_servers", json!({})), ("bridge_peers", json!({})), ("get_secret", json!({"name": "x"}))] {
        run_vs_direct(t, a);
    }
    // No broker socket at all: the same JSON-RPC error.
    let dir = work("nobroker");
    let gone = dir.join("none.sock");
    for (t, a) in [("list_sessions", json!({})), ("ssh_list_servers", json!({})), ("bridge_peers", json!({})), ("get_secret", json!({"name": "x"}))] {
        let d = session(Path::new(SIDECAR), &dir, &gone, &[call(t, a.clone())]).remove(0);
        let v = session(Path::new(SIDECAR), &dir, &gone, &[call("run_tool", json!({"id": format!("muya.{t}"), "arguments": a}))]).remove(0);
        let (d, v) = (parsed(&d), parsed(&v));
        assert!(d["error"]["code"].is_i64(), "{t}");
        assert_eq!((&d["error"]["code"], &d["error"]["message"]), (&v["error"]["code"], &v["error"]["message"]), "{t}");
    }
}

#[test]
fn run_tool_passes_a_locked_vault_through() {
    let mut m = HashMap::new();
    m.insert("get_secret".to_string(), json!({"ok": false, "error": LOCKED_MSG}));
    let direct = one(Path::new(SIDECAR), Stub::Scripted(m.clone()), call("get_secret", json!({"name": "x"}))).0;
    let via = one(Path::new(SIDECAR), Stub::Scripted(m), call("run_tool", json!({"id": "muya.get_secret", "arguments": {"name": "x"}}))).0;
    let v = parsed(&via);
    assert!(v.get("error").is_none() && v["result"]["isError"] == json!(true));
    assert_eq!(v["result"]["content"][0]["text"], LOCKED_MSG);
    assert_eq!(result_of(&via), result_of(&direct));
}

#[test]
fn run_tool_refuses_unknown_ids_without_touching_the_broker() {
    let dir = work("ids");
    for id in ["muya.run_tool", "muya.search_tools", "muya.describe_tool", "muya.bridge_nope", "muya.nope"] {
        let b = Broker::start(&dir, Stub::Silent);
        let t = Instant::now();
        let out = session(Path::new(SIDECAR), &dir, &b.sock, &[call("run_tool", json!({"id": id}))]).remove(0);
        assert!(t.elapsed() < Duration::from_secs(1), "{id} took {:?}", t.elapsed());
        assert_eq!(sc(&out)["error"]["kind"], "not_found", "{id}");
        assert!(b.requests().is_empty(), "{id} reached the broker");
    }
}

#[test]
fn undeclared_key_same_as_direct() {
    let dir = work("undecl");
    let list = parsed(&tools_list_line(&dir));
    let (mut refused, mut dispatched) = (0, 0);
    for t in list["result"]["tools"].as_array().unwrap().iter().take(45) {
        let name = t["name"].as_str().unwrap();
        let args = json!({"zz": 1});
        let direct_dir = work("ud");
        let b = Broker::start(&direct_dir, script());
        let d = session(Path::new(SIDECAR), &direct_dir, &b.sock, &[call(name, args.clone())]).remove(0);
        let d_req = b.requests();
        let b = Broker::start(&direct_dir, script());
        let v = session(Path::new(SIDECAR), &direct_dir, &b.sock, &[call("run_tool", json!({"id": format!("muya.{name}"), "arguments": args}))]).remove(0);
        let v_req = b.requests();
        let d_text = parsed(&d)["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
        if d_text.contains("has no argument 'zz'") {
            refused += 1;
            let e = &sc(&v)["error"];
            assert_eq!(e["kind"], "invalid_arguments", "{name}");
            assert_eq!(e["message"].as_str().unwrap(), d_text, "{name}");
            assert_eq!(e["schema"], t["inputSchema"], "{name}");
            assert!(d_req.is_empty() && v_req.is_empty(), "{name} reached the broker");
        } else {
            dispatched += 1;
            assert!(t["inputSchema"].get("properties").is_none(), "{name}");
            assert_eq!(result_of(&v), result_of(&d), "{name}");
            assert_eq!(v_req, d_req, "{name}");
            assert!(!d_req.is_empty(), "{name}: the dispatched call must reach the stub");
            assert!(!v.contains("has no argument"));
        }
    }
    println!("{refused}");
    println!("{dispatched}");
    assert_eq!((refused, dispatched), (40, 5));
}

#[test]
fn undeclared_key_literal_case() {
    let direct = one(Path::new(SIDECAR), script(), call("ssh_run", json!({"alias": "a", "zz": 1}))).0;
    let (via, req) = one(Path::new(SIDECAR), script(), call("run_tool", json!({"id": "muya.ssh_run", "arguments": {"alias": "a", "zz": 1}})));
    let text = parsed(&direct)["result"]["content"][0]["text"].as_str().unwrap().to_string();
    let e = &sc(&via)["error"];
    assert_eq!((e["kind"].as_str(), e["message"].as_str()), (Some("invalid_arguments"), Some(text.as_str())));
    assert!(e["schema"]["properties"]["alias"].is_object());
    assert!(req.is_empty());
}

#[test]
fn huge_ids_are_cut_in_messages() {
    let (r, _) = one(Path::new(SIDECAR), Stub::Silent, call("describe_tool", json!({"id": "muya.".to_string() + &"x".repeat(100_000)})));
    assert!(r.len() < 4_000, "{} bytes", r.len());
    assert_eq!(sc(&r)["error"]["kind"], "not_found");
}

#[test]
fn schema_mismatch_passes_through() {
    for (tool, args) in [
        ("ssh_run", json!({})),
        ("ssh_run", json!({"alias": 5})),
        ("track_plan", json!({"title": "t", "status": 5})),
        ("track_plan", json!({"title": "t", "status": "nope"})),
        ("ssh_run", json!("x")),
    ] {
        // Same working directory for both calls, emptied between (track_plan writes two files below it).
        let dir = work("mm");
        let cwd = dir.join("cwd");
        let b = Broker::start(&dir, script());
        let d = session(Path::new(SIDECAR), &dir, &b.sock, &[call(tool, args.clone())]).remove(0);
        let d_req = b.requests();
        std::fs::remove_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();
        let b = Broker::start(&dir, script());
        let v = session(Path::new(SIDECAR), &dir, &b.sock, &[call("run_tool", json!({"id": format!("muya.{tool}"), "arguments": args}))]).remove(0);
        assert_eq!(result_of(&v), result_of(&d), "{tool} {args}");
        assert_eq!(b.requests(), d_req);
        assert!(d_req.is_empty());
        assert!(!v.contains("invalid_arguments"));
        let r = &parsed(&v)["result"];
        if tool == "ssh_run" {
            assert_eq!(r["isError"], json!(true));
            assert_eq!(r["content"].as_array().unwrap().len(), 1);
            assert_eq!(r["content"][0]["text"], "missing required argument 'alias'");
            assert!(r.get("structuredContent").is_none());
        } else {
            assert_ne!(r["isError"], json!(true), "{r}");
        }
    }
}

#[test]
fn compact_mode_lists_seven_and_dispatches_everything() {
    let dir = work("compact");
    write_mode(&dir, r#"{"mcpToolMode":"compact"}"#);
    let full_dir = work("full");
    let full = parsed(&tools_list_line(&full_dir));
    let line = tools_list_line(&dir);
    assert_eq!(tool_names(&line), ["search_tools", "describe_tool", "run_tool", "list_sessions", "send_to_session", "bridge_send", "usage"]);
    for t in parsed(&line)["result"]["tools"].as_array().unwrap() {
        let same = full["result"]["tools"].as_array().unwrap().iter().find(|f| f["name"] == t["name"]).unwrap();
        assert_eq!(t, same);
    }
    for off in [None, Some(r#"{}"#), Some(r#"{"mcpToolMode":"full"}"#), Some(r#"{"mcpToolMode":"x"}"#), Some(r#"{"mcpToolMode":5}"#), Some("not json")] {
        let d = work("off");
        if let Some(s) = off {
            write_mode(&d, s);
        }
        assert_eq!(tool_names(&tools_list_line(&d)).len(), 48, "{off:?}");
    }
    let in_mode = |mode: Option<&str>, tool: &str, args: Value| {
        let d = work("cm");
        if let Some(m) = mode {
            write_mode(&d, m);
        }
        let b = Broker::start(&d, script());
        session(Path::new(SIDECAR), &d, &b.sock, &[call(tool, args)]).remove(0)
    };
    let compact = r#"{"mcpToolMode":"compact"}"#;
    assert_eq!(result_of(&in_mode(Some(compact), "ssh_list_servers", json!({}))), result_of(&in_mode(None, "ssh_list_servers", json!({}))));
    let c = in_mode(Some(compact), "ssh_run", json!({"zz": 1}));
    assert_eq!(result_of(&c), result_of(&in_mode(None, "ssh_run", json!({"zz": 1}))));
    assert!(c.contains("has no argument 'zz'"));
}

#[test]
fn connect_and_discovery_never_wait_on_a_silent_broker() {
    for mode in [None, Some(r#"{"mcpToolMode":"compact"}"#)] {
        let dir = work("silent");
        if let Some(m) = mode {
            write_mode(&dir, m);
        }
        let b = Broker::start(&dir, Stub::Silent);
        let mut reqs = vec![rpc(1, "initialize", json!({"protocolVersion": "2025-11-25"})), rpc(2, "tools/list", json!({}))];
        for q in ["ssh", "secret", "schedule", "file", "session"] {
            reqs.push(call("search_tools", json!({"query": q})));
        }
        for id in ["muya.ssh_run", "muya.usage", "muya.nope", "ssh_run", "github.x"] {
            reqs.push(call("describe_tool", json!({"id": id})));
        }
        let t = Instant::now();
        let out = session(Path::new(SIDECAR), &dir, &b.sock, &reqs);
        assert_eq!(out.len(), 12);
        assert!(t.elapsed() < Duration::from_secs(1), "took {:?}", t.elapsed());
        assert_eq!(b.conns.load(Ordering::SeqCst), 0);
        assert!(b.requests().is_empty());
    }
}

#[test]
fn meta_tool_descriptions_are_final() {
    let dir = work("desc50");
    let list = parsed(&tools_list_line(&dir));
    let d = |name: &str| list["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == name).unwrap()["description"].as_str().unwrap().to_string();
    assert_eq!(d("describe_tool"), "Return the description and input schema of one Muya tool by its id (muya.<tool>), as found with search_tools. A tool that is in your tool list already shows its schema there.");
    let run = d("run_tool");
    assert_eq!(run, "Run a Muya tool by its id (muya.<tool>) with the arguments its schema declares; the result is exactly what the tool itself returns. Use it only for a tool that is not in your tool list: a tool that is listed must be called directly by its name, so that permission rules and hooks written for that name apply.");
    assert!(run.contains("a tool that is listed must be called directly by its name"));
    let s = d("search_tools");
    let head = "Find Muya tools by what they do. Give a short plain-language query; the answer lists up to limit matching tools (default 5, at most 10) by id (muya.<tool>), with the input schema of the first three. A tool that is in your tool list is called directly by its name; use run_tool only for a tool that is not in your tool list. Catalog: ";
    let digest = s.strip_prefix(head).expect("the search_tools text, then the digest");
    assert!(digest.len() <= 600 && digest.contains("muya") && digest.contains("45"));
    for g in ["ssh 12", "sessions 9", "secrets 6", "operations 2", "schedules 7", "bridge 7", "misc 2"] {
        assert!(digest.contains(g), "{g}");
    }
    assert_eq!(digest, d_again(), "identical across two runs");
    fn d_again() -> String {
        let dir = work("desc50b");
        let list = parsed(&tools_list_line(&dir));
        let s = list["result"]["tools"][45]["description"].as_str().unwrap().to_string();
        s.split("Catalog: ").nth(1).unwrap().to_string()
    }
}

// ---- tests that need the classic oracle ----

#[test]
#[ignore = "needs the classic oracle (MUYA_CLASSIC_ORACLE)"]
fn initialize_equals_the_oracle_but_for_the_version() {
    let oracle = oracle();
    for pv in ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05", "1999-01-01"] {
        let req = rpc(1, "initialize", json!({"protocolVersion": pv}));
        let (n, _) = one(Path::new(SIDECAR), Stub::Silent, req.clone());
        let (o, _) = one(&oracle, Stub::Silent, req);
        let (mut n, mut o) = (parsed(&n)["result"].clone(), parsed(&o)["result"].clone());
        assert_ne!(n["serverInfo"]["version"], o["serverInfo"]["version"]);
        n["serverInfo"]["version"] = json!("V");
        o["serverInfo"]["version"] = json!("V");
        assert_eq!(n, o, "{pv}");
        assert!(n["capabilities"]["tools"].get("listChanged").is_none());
    }
}

#[test]
#[ignore = "needs the classic oracle (MUYA_CLASSIC_ORACLE)"]
fn zz_argument_same_as_the_oracle() {
    let oracle = oracle();
    let dir = work("zz");
    let list = parsed(&tools_list_line(&dir));
    let (mut with_props, mut without) = (0, 0);
    for t in list["result"]["tools"].as_array().unwrap().iter().take(45) {
        let name = t["name"].as_str().unwrap();
        let req = call(name, json!({"zz": 1}));
        let (n, n_req) = one(Path::new(SIDECAR), script(), req.clone());
        let (o, o_req) = one(&oracle, script(), req);
        assert_eq!(result_of(&n), result_of(&o), "{name}");
        assert_eq!(n_req, o_req, "{name}");
        if let Some(props) = t["inputSchema"]["properties"].as_object() {
            with_props += 1;
            let mut keys: Vec<&str> = props.keys().map(String::as_str).collect();
            keys.sort_unstable();
            let r = &parsed(&n)["result"];
            assert_eq!(r["isError"], json!(true), "{name}");
            assert_eq!(r["content"][0]["text"], format!("{name} has no argument 'zz' (it would have been ignored). Arguments: {}", keys.join(", ")));
            assert!(n_req.is_empty(), "{name}");
        } else {
            without += 1;
            assert!(!n.contains("has no argument"), "{name}");
            assert!(!n_req.is_empty(), "{name}: the dispatched call must reach the stub");
        }
    }
    println!("{with_props}");
    println!("{without}");
    assert_eq!((with_props, without), (40, 5));
}
