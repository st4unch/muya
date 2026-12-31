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

#[path = "../../../tests/mcp_tool_text.rs"]
mod mcp_text;

const SIDECAR: &str = env!("CARGO_BIN_EXE_muya-ssh-mcp");
/// FNV-1a of the full advertised tool list.
const TOOLS_HASH: &str = "100db98c";
const LOCKED_MSG: &str = "password store is locked — ask the operator to unlock it: the Unlock button at the bottom of Muya's Control page, or the Password Store tab; it stays open until this Mac is locked and unused for 15 minutes";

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
    /// When the stub last answered an op that is not `gw.record`.
    answered: Arc<Mutex<Option<Instant>>>,
    /// Remove the socket file right after answering an op that is not `gw.record` (AC-36, third condition).
    remove_after_reply: Arc<std::sync::atomic::AtomicBool>,
}

impl Broker {
    fn start(dir: &Path, stub: Stub) -> Broker {
        let sock = dir.join("b.sock");
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).expect("bind stub");
        let lines = Arc::new(Mutex::new(Vec::new()));
        let conns = Arc::new(AtomicUsize::new(0));
        let (l2, c2) = (lines.clone(), conns.clone());
        let answered = Arc::new(Mutex::new(None));
        let remove_after_reply = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (a2, r2, sock2) = (answered.clone(), remove_after_reply.clone(), sock.clone());
        let stub = Arc::new(stub);
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for conn in listener.incoming() {
                let Ok(conn) = conn else { break };
                c2.fetch_add(1, Ordering::SeqCst);
                let (l3, stub, a3, r3, sock3) = (l2.clone(), stub.clone(), a2.clone(), r2.clone(), sock2.clone());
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
                        // `null` in a script: read the line, answer nothing, keep the connection. `"close"`: hang up.
                        if reply.is_null() {
                            return;
                        }
                        let mut w = conn;
                        if reply == json!("close") {
                            let _ = w.shutdown(std::net::Shutdown::Both);
                            return;
                        }
                        let _ = writeln!(w, "{reply}");
                        if op != "gw.record" {
                            *a3.lock().unwrap() = Some(Instant::now());
                            if r3.load(Ordering::SeqCst) {
                                let _ = std::fs::remove_file(&sock3);
                            }
                        }
                    }
                });
            }
        });
        Broker { sock, lines, conns, answered, remove_after_reply }
    }

    /// The `gw.record` lines received so far, parsed.
    fn records(&self) -> Vec<Value> {
        self.lines.lock().unwrap().iter().filter(|l| l.contains("\"op\":\"gw.record\"")).map(|l| parsed(l)).collect()
    }

    /// Wait (bounded) until `n` records have arrived.
    fn wait_records(&self, n: usize) -> Vec<Value> {
        let end = Instant::now() + Duration::from_secs(10);
        while self.records().len() < n && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.records()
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
    session_with_format(bin, dir, sock, requests, "toon")
}

fn session_with_format(bin: &Path, dir: &Path, sock: &Path, requests: &[Value], format: &str) -> Vec<String> {
    let mut child = Command::new(bin)
        .env_clear()
        .env("MUYA_MCP_TEXT_FORMAT", format)
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir.join("home"))
        .env("MUYA_SSH_BROKER_SOCK", sock)
        .current_dir(dir.join("cwd"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Tool calls run side by side, so replies come back in the order they finish. Each request is sent under its own
    // id, the replies are put back in request order, and each gets the id its request was written with.
    const TAG: u64 = 1_000_000;
    {
        let mut si = child.stdin.take().unwrap();
        for (n, r) in requests.iter().enumerate() {
            let mut r = r.clone();
            if r.get("id").is_some() {
                r["id"] = json!(TAG + n as u64);
            }
            writeln!(si, "{r}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    let mut lines: Vec<(u64, String)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|line| {
            let n = serde_json::from_str::<Value>(line).ok().and_then(|v| v["id"].as_u64()).filter(|id| *id >= TAG);
            match n {
                Some(id) => {
                    let original = requests[(id - TAG) as usize]["id"].to_string();
                    (id, line.replacen(&format!("\"id\":{id}"), &format!("\"id\":{original}"), 1))
                }
                None => (u64::MAX, line.to_string()),
            }
        })
        .collect();
    lines.sort_by_key(|(id, _)| *id);
    lines.into_iter().map(|(_, line)| line).collect()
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

fn payload(reply: &Value) -> Value {
    assert!(reply.get("structuredContent").is_none(), "unexpected structured result");
    let data_block = usize::from(reply["isError"] == true);
    serde_json::from_str(reply["content"][data_block]["text"].as_str().unwrap()).unwrap()
}

fn sc(line: &str) -> Value {
    payload(&parsed(line)["result"])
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
fn full_list_is_the_golden_prefix_plus_twelve() {
    let dir = work("list");
    let line = tools_list_line(&dir);
    let golden = std::fs::read_to_string(repo_file("native/crates/muya-tool-catalog/tests/golden/tools-list-45.json")).unwrap();
    let golden = golden.strip_suffix('\n').unwrap();
    let prefix = golden.strip_suffix("]}}").expect("golden ends with the closing of its tools array");
    assert!(line.starts_with(prefix), "the first 45 tools are not the golden's bytes");
    assert!(line[prefix.len()..].starts_with(",{\"name\":\"mcp_add_server\""), "the Muya 5 tools come straight after the golden's 45");
    let names = tool_names(&line);
    assert_eq!(names.len(), 72);
    assert_eq!(names[45..50], ["mcp_add_server", "mcp_update_server", "mcp_list_servers", "mcp_remove_server", "list_terminals"]);
    assert_eq!(names[50..54], ["start_background_agent", "read_background_agents", "send_to_background_agent", "stop_background_agent"]);
    assert_eq!(names[54..60], ["list_crews", "save_crew", "run_crew", "read_crew_run", "continue_crew_run", "stop_crew_run"]);
    assert_eq!(names[60..63], ["search_resources", "read_resource", "load_resources"]);
    assert_eq!(names[63..68], ["muya_agent", "search_history", "read_history", "model_provider_propose", "background_agent_models"]);
    assert_eq!(names[68..], ["search_tools", "describe_tool", "run_tool", "set_reply_format"]);
    let snap = std::fs::read_to_string(repo_file("native/crates/muya-core/tests/snapshots/tools-list.json")).unwrap();
    assert_eq!(snap.strip_suffix('\n').unwrap(), line, "the regenerated snapshot is the line");
    let broker = Broker::start(&dir, Stub::Silent);
    let compat = session_with_format(Path::new(SIDECAR), &dir, &broker.sock, &[rpc(2, "tools/list", json!({}))], "json");
    assert_eq!(compat, [line.clone()], "text format must not affect tool discovery");
    for t in parsed(&line)["result"]["tools"].as_array().unwrap() {
        assert!(t.get("annotations").is_none(), "{}", t["name"]);
    }
}

#[test]
fn meta_tool_stray_key_is_ignored() {
    // Schemas first: none of the three carries additionalProperties.
    let dir = work("stray");
    let list = parsed(&tools_list_line(&dir));
    for t in list["result"]["tools"].as_array().unwrap().iter().skip(68).take(3) {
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
fn version_is_the_catalog_hash_in_every_prefs_state() {
    let states: [Option<&str>; 5] = [None, Some("{}"), Some(r#"{"mcpToolMode":"full"}"#), Some(r#"{"mcpToolMode":"compact"}"#), Some("not json {")];
    let want = format!("{}+tools-{TOOLS_HASH}", app_version());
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
        assert_eq!(payload(&r)["hits"], json!([]));
    }
    let r = search(json!({}));
    assert_eq!((r["isError"].clone(), payload(&r)["error"]["kind"].clone()), (json!(true), json!("invalid_arguments")));
    let n = |a: Value| payload(&search(a))["hits"].as_array().unwrap().len();
    assert_eq!(n(json!({"query": "ssh"})), 5);
    assert_eq!(n(json!({"query": "ssh", "limit": 3})), 3);
    assert_eq!(n(json!({"query": "ssh", "limit": 0})), 1);
    assert_eq!(n(json!({"query": "ssh", "limit": 50})), 10);
    let r = search(json!({"query": "ssh", "limit": "x"}));
    assert_eq!(payload(&r)["error"]["kind"], "invalid_arguments");
    let r = search(json!({"query": "ssh ".repeat(1250)}));
    assert_ne!(r["isError"], json!(true));
}

/// Muya is not running, or takes the question and never answers it: the tools known here are still found.
#[test]
fn a_search_without_the_daemon_still_answers_from_the_list() {
    for (model, inside) in [(true, false), (false, true), (true, true)] {
        for daemon in [false, true] {
            let dir = work("nodaemon");
            if model {
                let prefs = json!({"mcpSearchModel": {"cli": "claude", "model": "haiku", "mode": "always"}});
                std::fs::write(dir.join("home/.claude/muya-app.json"), prefs.to_string()).unwrap();
            }
            let list = json!({"entries": [], "servers": ["nested"], "searchInside": inside});
            std::fs::write(dir.join("home/.claude/muya-gateway-tools.json"), list.to_string()).unwrap();
            let sock = dir.join("s.sock");
            // Takes each connection and closes it.
            let closing = daemon.then(|| UnixListener::bind(&sock).unwrap());
            if let Some(listener) = closing {
                std::thread::spawn(move || listener.incoming().for_each(drop));
            }
            let mut child = Command::new(SIDECAR)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", dir.join("home"))
                .env("MUYA_SSH_BROKER_SOCK", &sock)
                .current_dir(dir.join("cwd"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            writeln!(child.stdin.take().unwrap(), "{}", call("search_tools", json!({"query": "run a command on a server"}))).unwrap();
            let out = child.wait_with_output().unwrap();
            let r = parsed(String::from_utf8_lossy(&out.stdout).lines().next().unwrap())["result"].clone();
            let found = payload(&r);
            let case = format!("model {model}, inside {inside}, daemon {daemon}: {r}");
            assert_ne!(r["isError"], json!(true), "{case}");
            assert!(!found["hits"].as_array().unwrap().is_empty(), "{case}");
            let mode = match (model, daemon) { (false, _) => Value::Null, (_, false) => json!("keyword"), _ => json!("keyword_fallback") };
            assert_eq!(found["searchMode"], mode, "{case}");
            assert_eq!(found["missing"].as_array().map_or(0, Vec::len), usize::from(inside), "what was not searched is named: {case}");
        }
    }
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
    let data = payload(&r);
    let hits = data["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 10);
    for (n, h) in hits.iter().enumerate() {
        let id = h["id"].as_str().unwrap();
        assert!(id.starts_with("muya.") && h["server"] == "muya");
        let name = id.strip_prefix("muya.").unwrap();
        assert!(!["search_tools", "describe_tool", "run_tool"].contains(&name));
        assert_eq!(h["description"].as_str().unwrap(), desc[name]);
        assert_eq!(h.get("inputSchema").is_some(), n < 3, "inputSchema on hit {n}");
    }
    assert_eq!(payload(&search(json!({"query": "zzzzqqq"})))["hits"], json!([]));
    let short = search(json!({"query": "usage limits", "limit": 1}));
    let data = payload(&short);
    assert_eq!(data["hits"][0]["id"], "muya.usage");
    assert_eq!(data["hits"][0]["readOnly"], true);
}

#[test]
fn text_format_preserves_redaction_downstream_results_and_terminal_hints() {
    let dir = work("text");
    std::fs::write(
        dir.join("home/.claude/muya-gateway-tools.json"),
        r#"{"entries":[],"servers":["fixture"]}"#,
    ).unwrap();
    let runs = json!([
        {"status":"success", "output":"received [redacted]"},
        {"status":"failed", "output":"not available", "exitCode":1},
    ]);
    let history = json!({"id":"daily", "running":false, "runs":runs});
    let hint = "'Reports' is a terminal tab (id 12, kind codex), not a Claude session — read_session reads its screen, send_terminal types into it";
    let downstream = json!({
        "content":[{"type":"text", "text":r#"{"ok":true}"#}],
        "structuredContent":{"rows":[{"label":"name", "value":"[redacted]"}]},
    });
    let replies = [
        ("schedule_history".into(), json!({"ok":true, "result":history})),
        ("usage".into(), json!({"ok":false, "error":hint})),
        ("gw.run".into(), downstream.clone()),
    ];
    let broker = Broker::start(&dir, Stub::Scripted(HashMap::from(replies)));
    let requests = [
        call("schedule_history", json!({"schedule_ref":"daily"})),
        call("usage", json!({"target":"Reports"})),
        call("run_tool", json!({"id":"fixture.list"})),
    ];
    let sidecar = Path::new(SIDECAR);
    let default = session(sidecar, &dir, &broker.sock, &requests);
    let legacy = session_with_format(sidecar, &dir, &broker.sock, &requests, "json");
    let formatted = &parsed(&default[0])["result"];
    let original = &parsed(&legacy[0])["result"];
    assert!(formatted.get("structuredContent").is_none());
    assert_eq!(original["structuredContent"], history);
    let decoded = mcp_text::decode_replies(std::slice::from_ref(formatted));
    assert_eq!(decoded[0]["runs"][0]["output"], "received [redacted]");
    assert_eq!(decoded[0]["runs"][0]["exitCode"], Value::Null);
    assert_eq!(formatted["content"][0]["text"], concat!(
        "id: daily\nrunning: false\nruns[2]{status,output,exitCode}:\n",
        "  success,\"received [redacted]\",null\n  failed,not available,1"
    ));
    assert_eq!(original["content"][0]["text"], serde_json::to_string_pretty(&history).unwrap());
    assert_eq!(default[1], legacy[1]);
    assert_eq!(parsed(&default[1])["result"]["content"][0]["text"], hint);
    assert_eq!(default[2], legacy[2]);
    assert_eq!(parsed(&default[2])["result"], downstream);
}

/// The broker's note on a `gw.run` (`muyaAudit`) never reaches the agent; it becomes `canonicalTool` and
/// `decision` in the audit record, and a refusal of the policy is recorded under its own outcome. The call may
/// wait for the operator's approval, so the sidecar waits longer than approval plus the tool's own limit.
#[test]
fn a_policy_note_is_removed_from_the_reply_and_recorded() {
    let dir = work("policy");
    std::fs::write(dir.join("home/.claude/muya-gateway-tools.json"), r#"{"entries":[],"servers":["fixture"]}"#).unwrap();
    let ok = json!({"content": [{"type": "text", "text": "done"}], "isError": false,
        "muyaAudit": {"canonicalTool": "list_things", "decision": "approved"}});
    let refused = json!({"content": [{"type": "text", "text": "The operator disabled fixture.look in Muya."}], "isError": true,
        "structuredContent": {"error": {"kind": "tool_disabled", "message": "The operator disabled fixture.look in Muya."}},
        "muyaAudit": {"canonicalTool": "list_things", "decision": "deny"}});
    for (reply, outcome, decision) in [(ok, "ok", "approved"), (refused, "tool_disabled", "deny")] {
        let b = Broker::start(&dir, Stub::Scripted(HashMap::from([("gw.run".to_string(), reply), ("gw.record".to_string(), json!({"ok": true, "recorded": true}))])));
        // A live session: the record is sent after the reply, and a session that ends at once may drop it.
        let mut live = Live::start(&dir, &b.sock);
        let out = live.call("run_tool", json!({"id": "fixture.look", "arguments": {"q": "SENTINEL-policy-note"}}));
        assert!(!out.to_string().contains("muyaAudit"), "{out}");
        let records = b.wait_records(1);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["id"], "fixture.look");
        assert_eq!((records[0]["outcome"].as_str(), records[0]["decision"].as_str(), records[0]["canonicalTool"].as_str()), (Some(outcome), Some(decision), Some("list_things")));
        assert!(!records[0].to_string().contains("SENTINEL"), "no argument value in the record");
    }
    // The client relay strips the note too.
    let relayed = json!({"content": [{"type": "text", "text": "done"}], "isError": false, "muyaAudit": {"canonicalTool": "list_things", "decision": "allow"}});
    let b = Broker::start(&dir, Stub::Scripted(HashMap::from([("gw.client_run".to_string(), relayed)])));
    let out = relay_session(&dir, &b.sock, "fixture", &[rpc(1, "tools/call", json!({"name": "look", "arguments": {}}))]);
    assert_eq!(out[0]["result"]["content"][0]["text"], "done");
    assert!(!out[0].to_string().contains("muyaAudit"), "{}", out[0]);
    let source = std::fs::read_to_string(repo_file("native/crates/muya-mcp/src/gateway.rs")).unwrap();
    assert!(source.contains("RUN_WAIT: Duration = Duration::from_secs(115)") && !source.contains("from_secs(72)"));
}

#[test]
fn describe_tool_cases() {
    let dir = work("desc");
    let list = parsed(&tools_list_line(&dir));
    let ssh_run = list["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == "ssh_run").unwrap().clone();
    let d = |id: &str| parsed(&one(Path::new(SIDECAR), Stub::Silent, call("describe_tool", json!({"id": id}))).0)["result"].clone();
    let r = d("muya.ssh_run");
    assert_eq!(payload(&r)["tool"]["inputSchema"], ssh_run["inputSchema"]);
    assert_eq!(payload(&r)["tool"]["id"], "muya.ssh_run");
    let r = d("muya.nope");
    let e = &payload(&r)["error"];
    assert_eq!((r["isError"].clone(), e["kind"].clone()), (json!(true), json!("not_found")));
    let sug: Vec<String> = e["suggestions"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    assert_eq!(sug.len(), 3);
    let names: Vec<String> = list["result"]["tools"].as_array().unwrap().iter().map(|t| format!("muya.{}", t["name"].as_str().unwrap())).collect();
    assert!(sug.iter().all(|s| names.contains(s)) && !sug.iter().any(|s| s.contains("_tool")));
    let r = d("ssh_run");
    assert_eq!(payload(&r)["error"]["kind"], "not_found");
    assert!(payload(&r)["error"]["suggestions"].as_array().unwrap().contains(&json!("muya.ssh_run")));
    assert_eq!(payload(&d("github.create_issue"))["error"]["kind"], "server_unavailable");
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
    for id in ["muya.bridge_nope", "muya.nope"] {
        let b = Broker::start(&dir, Stub::Silent);
        let t = Instant::now();
        let out = session(Path::new(SIDECAR), &dir, &b.sock, &[call("run_tool", json!({"id": id}))]).remove(0);
        assert!(t.elapsed() < Duration::from_secs(1), "{id} took {:?}", t.elapsed());
        assert_eq!(sc(&out)["error"]["kind"], "not_found", "{id}");
        assert!(b.requests().is_empty(), "{id} reached the broker");
    }
}

#[test]
fn gateway_meta_tools_are_called_directly() {
    let dir = work("meta-ids");
    let broker = Broker::start(&dir, Stub::Silent);
    let mut requests = vec![];
    for name in ["run_tool", "search_tools", "describe_tool"] {
        for via in ["run_tool", "describe_tool"] {
            requests.push(call(via, json!({"id": format!("muya.{name}")})));
        }
    }
    let replies = session(Path::new(SIDECAR), &dir, &broker.sock, &requests);
    assert_eq!(replies.len(), requests.len());
    for reply in replies {
        let error = &sc(&reply)["error"];
        assert_eq!(error["kind"], "call_directly");
        assert!(error["message"].as_str().unwrap().contains("Call it directly by name"));
        assert!(error.get("suggestions").is_none());
    }
    assert!(broker.requests().is_empty());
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
fn compact_mode_lists_nine_and_dispatches_everything() {
    let dir = work("compact");
    write_mode(&dir, r#"{"mcpToolMode":"compact"}"#);
    let full_dir = work("full");
    let full = parsed(&tools_list_line(&full_dir));
    let line = tools_list_line(&dir);
    assert_eq!(tool_names(&line), ["search_tools", "describe_tool", "run_tool", "muya_agent", "list_sessions", "list_terminals", "send_to_session", "usage", "set_reply_format"]);
    // Not listed, but a message from another Mac is still answered with it: the server says how to reach it.
    let hello = session(Path::new(SIDECAR), &dir, &dir.join("none.sock"), &[rpc(1, "initialize", json!({}))]).remove(0);
    assert!(hello.contains("run_tool") && hello.contains("muya.bridge_send"), "{hello}");
    // Every agent hears of Muya's agents before it starts a subagent of its own, and where the guide is.
    assert!(hello.contains("muya_agent") && hello.contains("muya:skill:muya-agents"), "{hello}");
    for t in parsed(&line)["result"]["tools"].as_array().unwrap() {
        let same = full["result"]["tools"].as_array().unwrap().iter().find(|f| f["name"] == t["name"]).unwrap();
        assert_eq!(t, same);
    }
    for off in [None, Some(r#"{}"#), Some(r#"{"mcpToolMode":"full"}"#), Some(r#"{"mcpToolMode":"x"}"#), Some(r#"{"mcpToolMode":5}"#), Some("not json")] {
        let d = work("off");
        if let Some(s) = off {
            write_mode(&d, s);
        }
        assert_eq!(tool_names(&tools_list_line(&d)).len(), 72, "{off:?}");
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

/// `tools/list` against a sidecar whose environment also carries `extra` (the shared `session()` sets none).
fn tools_list_with_env(dir: &Path, extra: &[(&str, &str)]) -> String {
    let b = Broker::start(dir, Stub::Silent);
    let mut child = Command::new(SIDECAR)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir.join("home"))
        .env("MUYA_SSH_BROKER_SOCK", &b.sock)
        .envs(extra.iter().copied())
        .current_dir(dir.join("cwd"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    writeln!(child.stdin.take().unwrap(), "{}", rpc(2, "tools/list", json!({}))).unwrap();
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().next().unwrap().to_string()
}

#[test]
fn a_scheduled_run_keeps_the_full_list_in_compact() {
    let full = tool_names(&tools_list_line(&work("schedfull")));
    assert_eq!(full.len(), 72);
    let compact = work("schedc");
    write_mode(&compact, r#"{"mcpToolMode":"compact"}"#);
    assert_eq!(tool_names(&tools_list_with_env(&compact, &[("MUYA_SCHEDULE", "1")])), full);
    assert_eq!(tool_names(&tools_list_with_env(&compact, &[])).len(), 9);
    assert_eq!(tool_names(&tools_list_with_env(&compact, &[("MUYA_SCHEDULE", "0")])).len(), 9);
    let fulld = work("schedf");
    write_mode(&fulld, r#"{"mcpToolMode":"full"}"#);
    assert_eq!(tool_names(&tools_list_with_env(&fulld, &[("MUYA_SCHEDULE", "1")])).len(), 72);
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
        // From Phase 3 on the audit sender may connect after a reply, for `gw.record` only (AC-30); the stub counts
        // connections of the connect path in AC-6 (connect.rs), where nothing is audited.
        assert!(b.requests().is_empty(), "a line whose op is not gw.record reached the stub");
    }
}

#[test]
fn meta_tool_descriptions_are_final() {
    let dir = work("desc50");
    let list = parsed(&tools_list_line(&dir));
    let d = |name: &str| list["result"]["tools"].as_array().unwrap().iter().find(|t| t["name"] == name).unwrap()["description"].as_str().unwrap().to_string();
    assert_eq!(d("describe_tool"), "Return the description and input schema of a tool by its exact id from search_tools, including <server>::<id> for inner tools. A tool that is in your tool list already shows its schema there.");
    let run = d("run_tool");
    assert_eq!(run, "Run a tool by its exact id from search_tools, including <server>::<id> for inner tools, with the arguments its schema declares. Use it only for a tool that is not in your tool list: a tool that is listed must be called directly by its name, so that permission rules and hooks written for that name apply.");
    assert!(run.contains("a tool that is listed must be called directly by its name"));
    let s = d("search_tools");
    let head = "Find Muya and connected MCP tools by what they do, including inner tools of gateways with inner search enabled. Give a short plain-language query. Returns up to limit tools (default 5, max 10). Use the exact id as returned, including <server>::<id> for inner tools. Call tools already in your tool list directly by name. Catalog: ";
    let digest = s.strip_prefix(head).expect("the search_tools text, then the digest");
    assert!(digest.len() <= 600 && digest.contains("muya") && digest.contains("68"));
    for g in ["ssh 12", "sessions 19", "secrets 6", "operations 2", "schedules 7", "bridge 7", "misc 2", "mcp 4", "resources 3"] {
        assert!(digest.contains(g), "{g}");
    }
    assert_eq!(digest, d_again(), "identical across two runs");
    fn d_again() -> String {
        let dir = work("desc50b");
        let list = parsed(&tools_list_line(&dir));
        let search = list["result"]["tools"].as_array().unwrap().iter()
            .find(|tool| tool["name"] == "search_tools").unwrap();
        let s = search["description"].as_str().unwrap();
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
        let dir = work("zzcompat");
        let broker = Broker::start(&dir, script());
        let n = session_with_format(Path::new(SIDECAR), &dir, &broker.sock, &[req.clone()], "json").remove(0);
        let n_req = broker.requests();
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

// ---- Phase 3: the audit sender (AC-35, AC-36, AC-51) ----------------------------------------------------------

/// A running sidecar whose stdin stays open, so the audit sender has time to work (it is abandoned at EOF).
struct Live {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    out: BufReader<std::process::ChildStdout>,
    next: u64,
}

impl Live {
    fn start(dir: &Path, sock: &Path) -> Live {
        let mut child = Command::new(SIDECAR)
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
        let stdin = child.stdin.take();
        let out = BufReader::new(child.stdout.take().unwrap());
        Live { child, stdin, out, next: 1 }
    }

    /// One request, its response line and the instant it was read.
    fn send(&mut self, method: &str, params: Value) -> (Value, Instant) {
        let id = self.next;
        self.next += 1;
        writeln!(self.stdin.as_mut().unwrap(), "{}", rpc(id, method, params)).unwrap();
        let mut line = String::new();
        self.out.read_line(&mut line).unwrap();
        (parsed(&line), Instant::now())
    }

    fn call(&mut self, name: &str, args: Value) -> Value {
        self.send("tools/call", json!({"name": name, "arguments": args})).0
    }

    fn eof_and_exit_time(mut self) -> Duration {
        let t = Instant::now();
        drop(self.stdin.take());
        let _ = self.child.wait();
        t.elapsed()
    }
}

fn rec_view(r: &Value) -> Value {
    json!([r["via"], r["id"], r["outcome"], r["unknownArgCount"], r["schemaMismatch"], r["argsSummary"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>())])
}

#[test]
fn audit_record_by_case() {
    let dir = work("audit");
    let mut m = HashMap::new();
    m.insert("list_sessions".to_string(), json!({"ok": true, "sessions": []}));
    m.insert("get_secret".to_string(), json!({"ok": false, "error": "no such secret"}));
    m.insert("bridge_peers".to_string(), json!("close"));
    m.insert("list_servers".to_string(), json!({"ok": true, "servers": []}));
    m.insert("gw.record".to_string(), json!({"ok": true, "recorded": true}));
    let b = Broker::start(&dir, Stub::Scripted(m));
    let mut s = Live::start(&dir, &b.sock);
    s.send("initialize", json!({"protocolVersion": "2025-11-25", "clientInfo": {"name": "claude-code", "version": "1"}}));
    // (tool, arguments, via, id, outcome, unknownArgCount, schemaMismatch, argsSummary keys) — the 13 rows of §6.1, then the extras.
    let rows: Vec<(&str, Value, &str, &str, &str, u64, Value, Vec<&str>)> = vec![
        ("search_tools", json!({"query": "!!!"}), "search_tools", "", "ok", 0, json!([]), vec!["query"]),
        ("search_tools", json!({"query": "x", "limit": "x"}), "search_tools", "", "invalid_arguments", 0, json!([]), vec!["query", "limit"]),
        ("describe_tool", json!({"id": "muya.ssh_run"}), "describe_tool", "muya.ssh_run", "ok", 0, json!([]), vec!["id"]),
        ("describe_tool", json!({"id": "muya.nope"}), "describe_tool", "", "not_found", 0, json!([]), vec!["id"]),
        ("describe_tool", json!({"id": "github.x"}), "describe_tool", "", "server_unavailable", 0, json!([]), vec!["id"]),
        ("describe_tool", json!({"id": 5}), "describe_tool", "", "invalid_arguments", 0, json!([]), vec!["id"]),
        ("run_tool", json!({"id": "muya.list_sessions"}), "run_tool", "muya.list_sessions", "ok", 0, json!([]), vec![]),
        ("run_tool", json!({"id": "muya.get_secret", "arguments": {"name": "x"}}), "run_tool", "muya.get_secret", "tool_error", 0, json!([]), vec!["name"]),
        ("run_tool", json!({"id": "muya.bridge_peers"}), "run_tool", "muya.bridge_peers", "protocol_error", 0, json!([]), vec![]),
        ("run_tool", json!({"id": "muya.ssh_run", "arguments": {"alias": "a", "zz": 1}}), "run_tool", "muya.ssh_run", "invalid_arguments", 1, json!([]), vec!["alias"]),
        ("run_tool", json!({"id": "muya.nope", "arguments": {"a": 1, "b": 2}}), "run_tool", "", "not_found", 2, json!([]), vec![]),
        ("run_tool", json!({"id": "github.x", "arguments": {"a": 1}}), "run_tool", "", "server_unavailable", 1, json!([]), vec![]),
        ("run_tool", json!({"arguments": {"a": 1}}), "run_tool", "", "invalid_arguments", 1, json!([]), vec![]),
        // an undeclared top-level key is ignored and counted (D40)
        ("search_tools", json!({"query": "x", "zz": 1}), "search_tools", "", "ok", 1, json!([]), vec!["query"]),
        ("describe_tool", json!({"id": "muya.ssh_run", "zz": 1}), "describe_tool", "muya.ssh_run", "ok", 1, json!([]), vec!["id"]),
        ("run_tool", json!({"id": "muya.list_sessions", "args": {}}), "run_tool", "muya.list_sessions", "ok", 1, json!([]), vec![]),
        // dispatched with an undeclared key (one of the five tools without properties, D33)
        ("run_tool", json!({"id": "muya.list_sessions", "arguments": {"zz": 1}}), "run_tool", "muya.list_sessions", "ok", 1, json!([]), vec![]),
        ("run_tool", json!({"id": "muya.list_sessions", "arguments": {"zz": 1}, "yy": 2}), "run_tool", "muya.list_sessions", "ok", 2, json!([]), vec![]),
        // refused, the mismatch recorded all the same
        ("run_tool", json!({"id": "muya.ssh_run", "arguments": {"zz": 1}}), "run_tool", "muya.ssh_run", "invalid_arguments", 1, json!(["alias"]), vec![]),
        // passed-through mismatches (D39)
        ("run_tool", json!({"id": "muya.ssh_run", "arguments": {}}), "run_tool", "muya.ssh_run", "tool_error", 0, json!(["alias"]), vec![]),
        ("run_tool", json!({"id": "muya.track_plan", "arguments": {"title": "t", "status": 5}}), "run_tool", "muya.track_plan", "ok", 0, json!(["status"]), vec!["title", "status"]),
        ("run_tool", json!({"id": "muya.track_plan", "arguments": {"title": "t", "status": "nope"}}), "run_tool", "muya.track_plan", "ok", 0, json!(["status"]), vec!["title", "status"]),
    ];
    for (tool, args, ..) in &rows {
        s.call(tool, args.clone());
    }
    let got = b.wait_records(rows.len());
    assert_eq!(got.len(), rows.len(), "records: {got:?}");
    for (i, (r, row)) in got.iter().zip(&rows).enumerate() {
        let want = json!([row.2, row.3, row.4, row.5, row.6, row.7]);
        assert_eq!(rec_view(r), want, "row {i}: {} {}", row.0, row.1);
        assert_eq!(r["client"], "claude");
        assert!(r["durationMs"].is_u64());
    }
    s.eof_and_exit_time();
}

#[test]
fn audit_goes_after_the_reply_and_never_holds_it() {
    let direct = {
        let dir = work("a36d");
        let mut m = HashMap::new();
        m.insert("list_sessions".to_string(), json!({"ok": true, "sessions": []}));
        let b = Broker::start(&dir, Stub::Scripted(m));
        let mut s = Live::start(&dir, &b.sock);
        let r = s.call("list_sessions", json!({}));
        s.eof_and_exit_time();
        r["result"].to_string()
    };
    for (cond, record_script) in [("unknown op", json!({"ok": false, "error": "unknown op 'gw.record'"})), ("never answers", Value::Null), ("socket removed", json!({"ok": true, "recorded": true}))] {
        let dir = work("a36");
        let mut m = HashMap::new();
        m.insert("list_sessions".to_string(), json!({"ok": true, "sessions": []}));
        m.insert("gw.record".to_string(), record_script);
        let b = Broker::start(&dir, Stub::Scripted(m));
        b.remove_after_reply.store(cond == "socket removed", Ordering::SeqCst);
        let mut s = Live::start(&dir, &b.sock);
        let (reply, at) = s.send("tools/call", json!({"name": "run_tool", "arguments": {"id": "muya.list_sessions"}}));
        let answered = b.answered.lock().unwrap().expect("the stub answered list_sessions");
        assert_eq!(reply["result"].to_string(), direct, "{cond}");
        assert!(at.saturating_duration_since(answered) < Duration::from_millis(50), "{cond}: reply came {:?} after the broker's answer", at.saturating_duration_since(answered));
        if cond == "never answers" {
            // 100 more meta-tool calls: the queue holds 64, the rest is dropped, the replies keep coming.
            for _ in 0..100 {
                s.call("search_tools", json!({"query": "ssh"}));
            }
            let t = s.eof_and_exit_time();
            assert!(t < Duration::from_secs(2), "exit took {t:?} after stdin EOF");
        } else {
            s.eof_and_exit_time();
        }
    }
}

#[test]
fn direct_calls_write_no_record_and_the_three_meta_tools_one_each() {
    let dir = work("a35");
    let mut m = HashMap::new();
    m.insert("list_servers".to_string(), json!({"ok": true, "servers": []}));
    m.insert("list_sessions".to_string(), json!({"ok": true, "sessions": []}));
    m.insert("gw.record".to_string(), json!({"ok": true, "recorded": true}));
    let b = Broker::start(&dir, Stub::Scripted(m));
    let mut s = Live::start(&dir, &b.sock);
    for _ in 0..10 {
        s.call("ssh_list_servers", json!({}));
    }
    s.call("search_tools", json!({"query": "ssh"}));
    s.call("describe_tool", json!({"id": "muya.ssh_run"}));
    s.call("run_tool", json!({"id": "muya.list_sessions"}));
    let got = b.wait_records(3);
    std::thread::sleep(Duration::from_millis(300));
    let got2 = b.records();
    assert_eq!(got.len(), 3);
    assert_eq!(got2.iter().map(|r| r["via"].as_str().unwrap().to_string()).collect::<Vec<_>>(), ["search_tools", "describe_tool", "run_tool"]);
    s.eof_and_exit_time();
}

// ---- the Muya 5 tools: mcp_add_server / mcp_list_servers / mcp_remove_server ----

fn mcp_stub() -> Stub {
    let mut m = HashMap::new();
    m.insert("gw.mcp_add".to_string(), json!({"ok": true, "server": {"name": "web", "kind": "remote", "tools": ["web.search"]}}));
    m.insert("gw.mcp_list".to_string(), json!({"ok": true, "servers": [{"name": "web", "kind": "remote", "addedByAgent": true}]}));
    m.insert("gw.mcp_update".to_string(), json!({"ok": true, "server": {"name": "web", "kind": "remote", "tools": ["web.search"]}}));
    m.insert("gw.mcp_remove".to_string(), json!({"ok": true, "removed": "web"}));
    Stub::Scripted(m)
}

#[test]
fn the_mcp_tools_forward_names_only_and_run_the_same_directly_and_through_run_tool() {
    let args = json!({"name": "web", "url": "https://mcp.example.com/mcp", "secret": "tavily-key", "sendAs": "query:tavilyApiKey"});
    let (direct, d_req) = one(Path::new(SIDECAR), mcp_stub(), call("mcp_add_server", args.clone()));
    let (via, v_req) = one(Path::new(SIDECAR), mcp_stub(), call("run_tool", json!({"id": "muya.mcp_add_server", "arguments": args.clone()})));
    assert_eq!(result_of(&direct), result_of(&via));
    assert_eq!(d_req, v_req);
    let sent: Value = serde_json::from_str(&d_req[0]).unwrap();
    assert_eq!(sent["op"], "gw.mcp_add");
    assert_eq!(sent["arguments"], args, "the arguments reach the broker as given: a secret is only a name");
    let r = parsed(&direct);
    assert_eq!(r["result"]["isError"], false);
    assert_eq!(payload(&r["result"])["server"]["tools"], json!(["web.search"]));
    let (upd, u_req) = one(Path::new(SIDECAR), mcp_stub(), call("mcp_update_server", json!({"name": "web", "secret": "other-key", "enabled": true})));
    assert_eq!(parsed(&u_req[0])["op"], "gw.mcp_update");
    assert_eq!(parsed(&u_req[0])["arguments"], json!({"name": "web", "secret": "other-key", "enabled": true}));
    assert_eq!(parsed(&upd)["result"]["isError"], false);
    for (tool, op, key) in [("mcp_list_servers", "gw.mcp_list", "servers"), ("mcp_remove_server", "gw.mcp_remove", "removed")] {
        let a = if tool == "mcp_remove_server" { json!({"name": "web"}) } else { json!({}) };
        let (out, req) = one(Path::new(SIDECAR), mcp_stub(), call(tool, a));
        assert_eq!(parsed(&req[0])["op"], op);
        assert!(payload(&parsed(&out)["result"]).get(key).is_some(), "{tool}: {out}");
    }
}

#[test]
fn the_mcp_tools_show_a_refusal_and_never_send_an_argument_the_schema_lacks() {
    let mut m = HashMap::new();
    m.insert("gw.mcp_add".to_string(), json!({"ok": false, "error": "mcp_add_server needs a verified Muya session: this caller is not running inside a Muya agent tab (Claude, Codex or opencode)"}));
    let (out, _) = one(Path::new(SIDECAR), Stub::Scripted(m), call("mcp_add_server", json!({"name": "web", "url": "https://x.example/mcp"})));
    let r = parsed(&out);
    assert_eq!(r["result"]["isError"], true);
    assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("verified Muya session"));
    // A key that could carry a value is refused before the broker is contacted.
    for key in ["value", "token", "headers", "sandbox", "zz"] {
        let (out, req) = one(Path::new(SIDECAR), mcp_stub(), call("mcp_add_server", json!({"name": "web", "command": "/bin/cat", key: "SENTINEL-value"})));
        assert_eq!(parsed(&out)["result"]["isError"], true, "{key}");
        assert!(req.is_empty(), "{key}: the broker was contacted: {req:?}");
        assert!(!out.contains("SENTINEL"), "{key}: the refusal repeats the value");
    }
}

/// `muya-ssh-mcp --client-server <name>` (the entry Claude Code runs for a client relay) against `sock`.
fn relay_session(dir: &Path, sock: &Path, server: &str, requests: &[Value]) -> Vec<Value> {
    let mut child = Command::new(SIDECAR)
        .args(["--client-server", server])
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
    String::from_utf8_lossy(&out.stdout).lines().map(parsed).collect()
}

/// A broker refusal reaches Claude Code's /mcp as itself; "relay unavailable" is kept for a broker that is not
/// there or did not answer with a refusal. The scripted reply is the shape `Failure::reply` builds
/// (muya-core `gateway/downstream/mod.rs`), with an `extra` field that must not be passed on.
#[test]
fn client_relay_tools_list_surfaces_the_brokers_refusal_and_only_its_kind_and_message() {
    let message = "The remote address violates the gateway's network policy.";
    let refusal = json!({"content": [{"type": "text", "text": message}], "isError": true, "structuredContent": {"error": {
        "kind": "egress_blocked", "message": message, "hint": "Check the server in Muya's MCP page.", "detail": "SENTINEL-extra"}}});
    let dir = work("relay");
    let b = Broker::start(&dir, Stub::Scripted(HashMap::from([("gw.client_tools".to_string(), refusal)])));
    let out = relay_session(&dir, &b.sock, "intra", &[rpc(1, "tools/list", json!({}))]);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0]["error"]["message"], message, "{}", out[0]);
    assert_eq!(out[0]["error"]["data"], json!({"kind": "egress_blocked"}));
    assert!(!out[0].to_string().contains("SENTINEL"), "{}", out[0]);
    assert!(b.requests().iter().any(|l| l.contains("\"op\":\"gw.client_tools\"") && l.contains("\"id\":\"intra\"")));

    // A reply that is not a broker refusal, and no broker at all: the generic message, as before.
    let dir = work("relay");
    let bare = json!({"content": [{"type": "text", "text": "x"}], "isError": true});
    let b = Broker::start(&dir, Stub::Scripted(HashMap::from([("gw.client_tools".to_string(), bare)])));
    let odd = relay_session(&dir, &b.sock, "intra", &[rpc(1, "tools/list", json!({}))]);
    assert_eq!(odd[0]["error"]["message"], "Muya's client relay is unavailable.", "{}", odd[0]);
    let gone = relay_session(&dir, &dir.join("missing.sock"), "intra", &[rpc(1, "tools/list", json!({}))]);
    assert_eq!(gone[0]["error"]["message"], "Muya's client relay is unavailable.", "{}", gone[0]);
    assert!(gone[0]["error"].get("data").is_none());

    // A successful list is passed through unchanged.
    let dir = work("relay");
    let tools = json!({"tools": [{"name": "t", "description": "d", "inputSchema": {"type": "object"}}]});
    let b = Broker::start(&dir, Stub::Scripted(HashMap::from([("gw.client_tools".to_string(), tools.clone())])));
    let ok = relay_session(&dir, &b.sock, "intra", &[rpc(1, "tools/list", json!({}))]);
    assert_eq!(ok[0]["result"], tools);
}

// ---- list_terminals: same rows in TOON and in JSON mode, never a pid ----

#[test]
fn list_terminals_answers_toon_by_default_and_json_with_the_same_fields() {
    let rows = json!([
        {"id": 3, "name": "build", "kind": "shell", "cwd": "/x/a", "waitingFor": null, "isCurrent": false, "claudeSession": null},
        {"id": 4, "name": "oc", "kind": "opencode", "cwd": "/x/b", "waitingFor": null, "isCurrent": true, "claudeSession": null},
        {"id": 5, "name": "cl", "kind": "claude", "cwd": "/x/c", "waitingFor": "permission prompt", "isCurrent": false, "claudeSession": "sess-1"},
    ]);
    let script = || {
        let mut m = HashMap::new();
        m.insert("list_terminals".to_string(), json!({"ok": true, "terminals": rows}));
        Stub::Scripted(m)
    };
    let run = |format: &str| {
        let dir = work("lt");
        let b = Broker::start(&dir, script());
        let out = session_with_format(Path::new(SIDECAR), &dir, &b.sock, &[call("list_terminals", json!({}))], format);
        (parsed(&out[0])["result"].clone(), b.requests())
    };
    let (toon, req) = run("toon");
    assert!(req[0].contains(r#""op":"list_terminals""#), "{req:?}");
    assert!(toon.get("structuredContent").is_none(), "TOON replies carry text only");
    let text = toon["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("terminals[3]{id,name,kind,cwd,waitingFor,isCurrent,claudeSession}"), "{text}");
    for needle in ["build", "opencode", "permission prompt", "sess-1"] {
        assert!(text.contains(needle), "{needle} in {text}");
    }
    let (json_mode, _) = run("json");
    assert_eq!(json_mode["structuredContent"]["terminals"], rows, "JSON mode: every field of every row");
    assert!(json_mode["content"][0]["text"].as_str().unwrap().contains("[opencode] id=4"));
    assert_eq!(toon["isError"], json!(false));
}

/// One door for a single agent and a crew: the broker sees the operation that already exists, with its rights and limits.
#[test]
fn muya_agent_starts_an_agent_or_a_crew() {
    let ask = |args: Value| one(Path::new(SIDECAR), script(), call("muya_agent", args));
    let sent = |req: &[String]| parsed(req.last().expect("a request to the broker"));
    let (_, req) = ask(json!({"task": "count", "cwd": "/w", "role": "worker", "tools": ["ssh"]}));
    let r = sent(&req);
    assert_eq!((&r["op"], &r["task"], &r["role"], &r["tools"]), (&json!("start_background_agent"), &json!("count"), &json!("worker"), &json!(["ssh"])), "{r}");
    assert!(r["name"].as_str().unwrap().starts_with("worker-"), "{r}");
    let (_, req) = ask(json!({"task": "count", "cwd": "/w", "name": "mine"}));
    assert_eq!(sent(&req)["name"], "mine");
    assert!(sent(&req).get("tools").is_none());
    let (_, req) = ask(json!({"task": "count", "cwd": "/w", "tools": []}));
    assert_eq!(sent(&req)["tools"], json!([]));
    let (_, req) = ask(json!({"task": "ship it", "cwd": "/w", "crew": "Developer", "projectRules": true}));
    let r = sent(&req);
    assert_eq!((&r["op"], &r["name"], &r["goal"], &r["cwd"], &r["projectRules"]), (&json!("run_crew"), &json!("Developer"), &json!("ship it"), &json!("/w"), &json!(true)), "{r}");
    let (_, req) = ask(json!({"task": "ship it", "cwd": "/w", "crew": "Developer", "tools": []}));
    assert_eq!(sent(&req)["tools"], json!([]));
    for (args, why) in [(json!({"cwd": "/w"}), "'task'"), (json!({"task": "x"}), "'cwd'"), (json!({"task": "x", "cwd": "/w", "crew": "Developer", "role": "worker"}), "'role'")] {
        let (r, req) = ask(args);
        assert!(parsed(&r)["result"]["isError"] == true && r.contains(why) && req.is_empty(), "{r}");
    }
}
