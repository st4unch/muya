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
fn version_line_is_app_version_plus_the_phase_1_hash() {
    let home = throwaway("b");
    let out = run(&home.join("no-such.sock"), &home, &["--version"], "");
    // Phase 2 (AC-4, AC-17): the list grew by the three meta-tools, so the Phase 1 value 865da32e (printed by the
    // classic oracle at BASE, progress file "Classic oracle") is replaced by the hash of the 48-tool list.
    assert_eq!(out.trim_end(), format!("muya-mcp {}+tools-9b1dc852", app_version()));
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
