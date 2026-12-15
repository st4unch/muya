use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

pub fn decode_replies(replies: &[Value]) -> Vec<Value> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/mcp_tool_text.py");
    let mut child = Command::new("python3")
        .arg("-I")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the MCP text decoder");
    serde_json::to_writer(child.stdin.take().unwrap(), replies).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "MCP text decoder failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
