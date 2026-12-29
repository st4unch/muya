//! AC-44: direct-call parity of the native sidecar with the classic oracle (the sidecar compiled from the
//! BASE source). Run with `cargo test -p muya-mcp direct_parity_45 -- --include-ignored --nocapture`.
//! The oracle is `MUYA_CLASSIC_ORACLE` (default native/target/oracle/muya-ssh-mcp-base); the binary under
//! test is `MUYA_PARITY_SIDECAR` (default: the sidecar cargo built for this package). A missing file panics.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

#[path = "../../../tests/mcp_tool_text.rs"]
mod mcp_text;

fn native_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn require_exe(var: &str, default: PathBuf) -> PathBuf {
    let p = std::env::var_os(var).map(PathBuf::from).unwrap_or(default);
    let ok = std::fs::metadata(&p).map(|m| {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    });
    assert!(ok.unwrap_or(false), "{var}: {} is not an executable file", p.display());
    p
}

struct Stub {
    sock: PathBuf,
    lines: Arc<Mutex<Vec<String>>>,
}

/// A test-owned broker: answers by `op` from `replies`, or `{"ok":false,"error":"E"}` for all when `all_error`.
fn start_stub(dir: &Path, replies: HashMap<String, Value>, all_error: bool) -> Stub {
    let sock = dir.join("b.sock");
    let _ = std::fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock).expect("bind stub");
    let lines = Arc::new(Mutex::new(Vec::new()));
    let l2 = lines.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { break };
            let l3 = l2.clone();
            let replies = replies.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(conn.try_clone().unwrap());
                let mut line = String::new();
                if r.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                let line = line.trim_end().to_string();
                let op = serde_json::from_str::<Value>(&line)
                    .ok()
                    .and_then(|v| v.get("op").and_then(Value::as_str).map(str::to_string))
                    .unwrap_or_default();
                l3.lock().unwrap().push(line);
                let reply = if all_error {
                    json!({"ok": false, "error": "E"})
                } else {
                    replies.get(&op).cloned().unwrap_or_else(|| json!({"ok": false, "error": "no scripted reply"}))
                };
                let mut w = conn;
                let _ = writeln!(w, "{reply}");
            });
        }
    });
    Stub { sock, lines }
}

struct Run {
    response: String,
    requests: Vec<String>,
    files: Vec<(String, Vec<u8>)>,
}

fn run_once(bin: &Path, work: &Path, tool: &str, args: &Value, replies: HashMap<String, Value>, all_error: bool, format: &str) -> Run {
    // Same HOME and working directory for both binaries, emptied between the two runs.
    let _ = std::fs::remove_dir_all(work);
    std::fs::create_dir_all(work.join("home")).unwrap();
    std::fs::create_dir_all(work.join("cwd")).unwrap();
    let stub = start_stub(work, replies, all_error);
    let mut child = Command::new(bin)
        .env_clear()
        .env("MUYA_MCP_TEXT_FORMAT", format)
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", work.join("home"))
        .env("MUYA_SSH_BROKER_SOCK", &stub.sock)
        .current_dir(work.join("cwd"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn sidecar");
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}});
    let call = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":tool,"arguments":args}});
    {
        let mut si = child.stdin.take().unwrap();
        writeln!(si, "{init}").unwrap();
        writeln!(si, "{call}").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let response = text.lines().nth(1).unwrap_or("").to_string();
    let requests = stub.lines.lock().unwrap().clone();
    let mut files = Vec::new();
    collect(&work.join("cwd"), &work.join("cwd"), &mut files);
    Run { response, requests, files }
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.path());
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            collect(root, &p, out);
        } else {
            out.push((p.strip_prefix(root).unwrap().display().to_string(), std::fs::read(&p).unwrap()));
        }
    }
}

/// Replace the value of every string key in `keys` (also inside JSON embedded in a string) by "<masked>".
fn mask(s: &str, keys: &[String]) -> String {
    let mut s = s.to_string();
    for k in keys {
        for q in ["\"", "\\\""] {
            let needle = format!("{q}{k}{q}:{q}");
            let mut out = String::new();
            let mut rest = s.as_str();
            while let Some(i) = rest.find(&needle) {
                let start = i + needle.len();
                out.push_str(&rest[..start]);
                out.push_str("<masked>");
                let end = rest[start..].find(q).map(|e| start + e).unwrap_or(rest.len());
                rest = &rest[end..];
            }
            out.push_str(rest);
            s = out;
        }
    }
    s
}

#[test]
#[ignore = "needs the classic oracle (MUYA_CLASSIC_ORACLE)"]
fn direct_parity_45() {
    let oracle = require_exe("MUYA_CLASSIC_ORACLE", native_dir().join("target/oracle/muya-ssh-mcp-base"));
    let under_test = require_exe("MUYA_PARITY_SIDECAR", PathBuf::from(env!("CARGO_BIN_EXE_muya-ssh-mcp")));
    let table: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parity_table.json")).unwrap()).unwrap();
    assert_eq!(table.len(), 45, "one row per tool");
    let tmp = std::env::temp_dir().join(format!("mp{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let (mut compared, mut reached) = (0, 0);
    let mut masked_report: Vec<String> = Vec::new();
    for pass in ["success", "error"] {
        for row in &table {
            let tool = row["tool"].as_str().unwrap();
            let args = &row["args"];
            let replies: HashMap<String, Value> =
                row["replies"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            let all_error = pass == "error";
            let keys: Vec<String> = row["mask"].as_array().map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect()).unwrap_or_default();
            let w = tmp.join("w");
            let o1 = run_once(&oracle, &w, tool, args, replies.clone(), all_error, "json");
            let o2 = run_once(&oracle, &w, tool, args, replies.clone(), all_error, "json");
            let n = run_once(&under_test, &w, tool, args, replies.clone(), all_error, "json");
            // A field the oracle itself changes between two runs is compared masked; it is named in the row.
            if o1.response != o2.response || o1.requests != o2.requests {
                assert!(!keys.is_empty(), "{tool} ({pass}): the oracle differs from itself and the row masks nothing");
                masked_report.push(format!("{tool}: {}", keys.join(",")));
            }
            let (m_o, m_n) = (mask(&o1.response, &keys), mask(&n.response, &keys));
            assert_eq!(m_o, m_n, "{tool} ({pass}): response lines differ");
            let req = |r: &Run| r.requests.iter().map(|l| mask(l, &keys)).collect::<Vec<_>>();
            assert_eq!(req(&o1), req(&n), "{tool} ({pass}): broker request lines differ");
            if tool == "track_plan" {
                assert!(o1.requests.is_empty() && n.requests.is_empty(), "track_plan never contacts the broker");
                assert!(!o1.files.is_empty(), "track_plan wrote no file");
                assert_eq!(o1.files, n.files, "track_plan files differ");
            } else {
                let has_op = |r: &Run| r.requests.iter().any(|l| serde_json::from_str::<Value>(l).ok().and_then(|v| v["op"].as_str().map(|s| !s.is_empty())).unwrap_or(false));
                assert!(has_op(&o1) && has_op(&n), "{tool} ({pass}): a binary did not reach the broker with a non-empty op");
            }
            if pass == "success" {
                let is_err = serde_json::from_str::<Value>(&o1.response).ok().map(|v| v["result"]["isError"] == json!(true)).unwrap_or(false);
                match row["expectError"].as_str() {
                    Some(reason) => assert!(!reason.is_empty() && is_err, "{tool}: expectError row must error"),
                    None => assert!(!is_err, "{tool}: the oracle's result for the row is an error: {}", o1.response),
                }
                compared += 1;
                if tool != "track_plan" {
                    reached += 1;
                }
            }
        }
    }
    println!("masked fields (oracle differs from itself): {}", if masked_report.is_empty() { "none".into() } else { masked_report.join("; ") });
    println!("{compared} compared, {reached} reached the broker");
    assert_eq!((compared, reached), (45, 44));
    let _ = std::fs::remove_dir_all(&tmp);
}


#[test]
fn all_schema_less_muya_tool_fields_survive_text_rendering() {
    let binary = Path::new(env!("CARGO_BIN_EXE_muya-ssh-mcp"));
    let mut cases: Vec<Value> = serde_json::from_str(include_str!("parity_table.json")).unwrap();
    assert_eq!(cases.len(), 45, "cover all direct tools");
    let sentinel = "comma, \"quoted\"\nnew row";
    cases.iter_mut().find(|row| row["tool"] == "list_sessions").unwrap()["replies"]["list_sessions"]["sessions"] = json!([
        {"id":"self","name":sentinel,"cwd":"/work","kind":"claude","status":"waiting-for-input","waitingFor":sentinel,"isCurrent":true},
        {"id":"shell:4","name":"null","cwd":"/work/term","kind":"shell","status":"idle","waitingFor":null,"isCurrent":false},
    ]);
    let jobs: Vec<_> = (0..6).map(|i| {
        let mut job = json!({
            "id": format!("job-{i}"), "name": sentinel, "prompt": sentinel, "provider": "claude",
            "folder": "/work", "enabled": true, "timeoutMin": 5, "bypass": false, "nextRun": 1782925223000_i64,
            "schedule": {"kind":"weekly","days":[1,2],"time":"03:30","extraTimes":["18:00"]},
            "last": {"started":1782913600000_i64,"status":"success"},
        });
        if i == 0 { job["target"] = Value::Null; }
        if i == 1 { job["target"] = json!({"name":sentinel,"id":"target"}); }
        if i == 2 { job["target"] = json!(""); }
        job
    }).collect();
    cases.iter_mut().find(|row| row["tool"] == "schedules_list").unwrap()["replies"]["schedules_list"]["result"] =
        json!({"jobs":jobs, "timersActive":true, "runner":"here"});
    let pending = json!({
        "name": "example", "kind": "local", "program": "/bin/cat", "args": [sentinel],
        "enabled": false, "status": "pending_approval", "toolCount": 0, "auth": "none",
        "addedByAgent": true, "pendingApproval": true, "tools": [],
    });
    let operator = json!({"name": "operator", "addedByAgent": false});
    cases.extend([
        json!({"tool":"mcp_add_server","args":{"name":"example","program":"/bin/cat"},"replies":{
            "gw.mcp_add":{"ok":true,"server":pending}
        }}),
        json!({"tool":"mcp_update_server","args":{"name":"example","args":[sentinel]},"replies":{
            "gw.mcp_update":{"ok":true,"server":pending}
        }}),
        json!({"tool":"mcp_list_servers","args":{},"replies":{
            "gw.mcp_list":{"ok":true,"servers":[pending,operator]}
        }}),
        json!({"tool":"mcp_remove_server","args":{"name":"example"},"replies":{
            "gw.mcp_remove":{"ok":true,"removed":"example"}
        }}),
    ]);
    cases.extend([
        json!({"tool":"search_tools","args":{"query":"ssh"},"replies":{}}),
        json!({"tool":"describe_tool","args":{"id":"muya.list_sessions"},"replies":{}}),
        json!({"tool":"run_tool","args":{"id":"muya.list_sessions"},"replies":{
            "list_sessions":{"ok":true,"sessions":[{"id":"caller","kind":"claude","waitingFor":sentinel,"isCurrent":true}]}
        }}),
    ]);

    let tmp = std::env::temp_dir().join(format!("mp-text-{}", std::process::id()));
    let mut checks = Vec::new();
    for row in &cases {
        let name = row["tool"].as_str().unwrap();
        let replies: HashMap<String, Value> = row["replies"].as_object().unwrap()
            .iter().map(|(key, value)| (key.clone(), value.clone())).collect();
        let legacy = run_once(binary, &tmp, name, &row["args"], replies.clone(), false, "json");
        let modern = run_once(binary, &tmp, name, &row["args"], replies, false, "toon");
        assert_eq!(legacy.requests.iter().filter(|line| !line.contains("gw.record")).count(),
                   modern.requests.iter().filter(|line| !line.contains("gw.record")).count(), "{name}");
        let old: Value = serde_json::from_str::<Value>(&legacy.response).unwrap()["result"].clone();
        let new: Value = serde_json::from_str::<Value>(&modern.response).unwrap()["result"].clone();
        assert!(new.get("structuredContent").is_none(), "{name}");
        assert_eq!(new["isError"], old["isError"], "{name}");
        if name.starts_with("mcp_") {
            assert_eq!(old["isError"], false, "{name}");
            assert!(old.get("structuredContent").is_some(), "{name}");
        }
        if matches!(name, "mcp_add_server" | "mcp_update_server") {
            assert_eq!(new["content"][1]["text"], old["content"][0]["text"], "{name}");
            assert!(new["content"][1]["text"].as_str().unwrap().contains("waits for the operator's approval"), "{name}");
        }
        if let Some(data) = old.get("structuredContent") {
            if old["isError"] == true {
                assert_eq!(new["content"][0]["text"], old["content"][0]["text"], "{name}");
            }
            if name == "list_sessions" {
                assert!(new["content"][0]["text"].as_str().unwrap().starts_with("sessions[2]{"));
            }
            if name == "schedules_list" {
                assert!(new["content"][0]["text"].as_str().unwrap().contains("jobsJsonColumns"));
            }
            checks.push((name, data.clone(), new));
        } else {
            assert_eq!(old, new, "{name}");
        }
    }
    let decoded = mcp_text::decode_replies(&checks.iter().map(|(_, _, reply)| reply.clone()).collect::<Vec<_>>());
    for ((name, original, _), decoded) in checks.iter().zip(decoded) {
        assert_fields(original, &decoded, name);
        if *name == "schedules_list" || name.starts_with("mcp_") {
            assert_eq!(original, &decoded, "{name} round trip must preserve absent values too");
        }
    }
    std::fs::remove_dir_all(tmp).unwrap();
}

fn assert_fields(original: &Value, decoded: &Value, path: &str) {
    match (original, decoded) {
        (Value::Object(original), Value::Object(decoded)) => {
            for (key, expected) in original {
                let child = format!("{path}.{key}");
                let value = decoded.get(key).unwrap_or_else(|| panic!("missing {child}"));
                assert_fields(expected, value, &child);
            }
        }
        (Value::Array(original), Value::Array(decoded)) => {
            assert_eq!(original.len(), decoded.len(), "{path}");
            for (i, (expected, value)) in original.iter().zip(decoded).enumerate() {
                assert_fields(expected, value, &format!("{path}[{i}]"));
            }
        }
        (Value::Number(original), Value::Number(decoded)) if original.is_f64() || decoded.is_f64() => {
            assert_eq!(original.as_f64(), decoded.as_f64(), "{path}");
        }
        _ => assert_eq!(original, decoded, "{path}"),
    }
}
