//! A long tool call does not hold up the next one: two calls of one client run at the same time, and a
//! `tools/list` sent after them is answered before either finishes.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SIDECAR: &str = env!("CARGO_BIN_EXE_muya-ssh-mcp");
const BROKER_DELAY: Duration = Duration::from_secs(2);

#[test]
fn two_tool_calls_run_at_the_same_time() {
    let home = std::env::temp_dir().join(format!("mcq{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let sock = home.join("broker.sock");

    // A broker that takes BROKER_DELAY to answer every request, each connection on its own thread.
    let listener = UnixListener::bind(&sock).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut line = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let _ = reader.read_line(&mut line);
                std::thread::sleep(BROKER_DELAY);
                let mut stream = stream;
                let _ = stream.write_all(b"{\"ok\":true,\"secrets\":[]}\n");
            });
        }
    });

    let input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_secrets","arguments":{}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"list_secrets","arguments":{}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        "\n",
    );
    let started = Instant::now();
    let mut child = Command::new(SIDECAR)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("MUYA_SSH_BROKER_SOCK", &sock)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    child.wait().unwrap();
    let elapsed = started.elapsed();

    let ids: Vec<i64> = out
        .lines()
        .map(|l| {
            serde_json::from_str::<serde_json::Value>(l).unwrap()["id"]
                .as_i64()
                .unwrap()
        })
        .collect();
    // Both calls are answered, after stdin closed too (the process waits for running calls).
    assert!(ids.contains(&3) && ids.contains(&4), "replies: {ids:?}");
    // tools/list does not wait behind the two slow calls.
    assert_eq!(&ids[..2], &[1, 2], "replies: {ids:?}");
    // One after the other would take 2 × BROKER_DELAY.
    assert!(
        elapsed < BROKER_DELAY * 2 - Duration::from_millis(300),
        "took {elapsed:?}"
    );
    for line in out
        .lines()
        .filter(|l| l.contains("\"id\":3") || l.contains("\"id\":4"))
    {
        assert!(line.contains("\"isError\":false"), "{line}");
    }
}
