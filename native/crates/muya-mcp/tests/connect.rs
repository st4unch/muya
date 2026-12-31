//! AC-3, AC-4, AC-6: the connect path (`initialize`, `tools/list`, `--version`) of the native sidecar.

use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SIDECAR: &str = env!("CARGO_BIN_EXE_muya-ssh-mcp");
const INIT: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#;
const LIST: &str = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;

fn repo_file(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").join(rel)
}

fn throwaway(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mc{tag}{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn app_version() -> String {
    let pkg: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(repo_file("package.json")).unwrap()).unwrap();
    pkg["version"].as_str().unwrap().to_string()
}

fn run(sock: &Path, home: &Path, args: &[&str], input: &str) -> String {
    let mut child = Command::new(SIDECAR)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("MUYA_SSH_BROKER_SOCK", sock)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let mut out = String::new();
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    child.wait().unwrap();
    out
}

#[test]
fn tools_list_is_the_snapshot_byte_for_byte() {
    let home = throwaway("a");
    let out = run(&home.join("no-such.sock"), &home, &[], &format!("{INIT}\n{LIST}\n"));
    let second = out.lines().nth(1).expect("a second output line");
    let snap = std::fs::read_to_string(repo_file("native/crates/muya-core/tests/snapshots/tools-list.json")).unwrap();
    assert_eq!(second, snap.strip_suffix('\n').unwrap_or(&snap));
}

#[test]
fn version_line_is_app_version_plus_the_catalog_hash() {
    let home = throwaway("b");
    let out = run(&home.join("no-such.sock"), &home, &["--version"], "");
    // The hash covers the names and arguments of the whole list, including the agent MCP and reply format tools.
    assert_eq!(out.trim_end(), format!("muya-mcp {}+tools-100db98c", app_version()));
}

#[test]
fn connect_path_never_touches_a_silent_broker() {
    let home = throwaway("c");
    let sock = home.join("b.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let conns = Arc::new(AtomicUsize::new(0));
    let c2 = conns.clone();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for s in listener.incoming().flatten() {
            c2.fetch_add(1, Ordering::SeqCst);
            held.push(s); // accepts, never answers
        }
    });
    let t = Instant::now();
    let out = run(&sock, &home, &[], &format!("{INIT}\n{LIST}\n"));
    assert!(t.elapsed() < Duration::from_secs(1), "initialize + tools/list took {:?}", t.elapsed());
    assert_eq!(out.lines().count(), 2);
    let t = Instant::now();
    let v = run(&sock, &home, &["--version"], "");
    assert!(t.elapsed() < Duration::from_secs(1) && v.starts_with("muya-mcp "));
    assert_eq!(conns.load(Ordering::SeqCst), 0, "the connect path opened a broker connection");
}

#[test]
fn reach6_a_tab_cannot_list_or_call_request_tools() {
    let home = throwaway("tab");
    let ask = serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
        "name": "request_tools", "arguments": {"group": "ssh", "reason": "Check a host."}
    }});
    let out = run(&home.join("no-such.sock"), &home, &[], &format!("{INIT}\n{LIST}\n{ask}\n"));
    let lines = out.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()).collect::<Vec<_>>();
    assert!(!lines[1]["result"]["tools"].as_array().unwrap().iter().any(|t| t["name"] == "request_tools"));
    assert_eq!(lines[2]["result"]["isError"], true);
    assert!(lines[2]["result"]["content"][0]["text"].as_str().unwrap().contains("only a background agent"));
}

#[test]
fn reach6_background_sidecar_lists_the_tool_and_acknowledges_its_reply() {
    use serde_json::{json, Value};
    use std::io::{BufRead, BufReader};
    let home = throwaway("bg");
    let sock = home.join("b.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mock = std::thread::spawn(move || {
        for (op, reply) in [
            ("background_tools", json!({"ok": true, "tools": ["request_tools"]})),
            ("request_tools", json!({"ok": true, "message": "Attached. Muya restarts you with these tools; end your turn.", "restartId": "fixture"})),
            ("background_tools_received", json!({"ok": true})),
        ] {
            let end = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
                    Err(e) => panic!("waiting for {op}: {e}"),
                }
            };
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let v: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(v["op"], op);
            if op == "background_tools_received" {
                assert_eq!(v["restartId"], "fixture");
            } else if op == "request_tools" {
                assert_eq!(v["arguments"], json!({"group": "mcp", "reason": "Read a ticket."}));
            }
            writeln!(stream, "{reply}").unwrap();
        }
    });
    let ask = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
        "name": "request_tools", "arguments": {"group": "mcp", "reason": "Read a ticket."}
    }});
    let out = run(&sock, &home, &["--agent"], &format!("{INIT}\n{LIST}\n{ask}\n"));
    mock.join().unwrap();
    let lines = out.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).collect::<Vec<_>>();
    assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(lines[1]["result"]["tools"][0]["name"], "request_tools");
    assert_eq!(lines[2]["result"]["isError"], false);
    assert!(lines[2]["result"].to_string().contains("Attached. Muya restarts you"));
    assert!(!lines[2]["result"].to_string().contains("fixture"));
    std::fs::remove_dir_all(&home).unwrap();
}
