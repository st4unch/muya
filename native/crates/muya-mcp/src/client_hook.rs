//! Audit-only PostToolUse endpoint for client-owned MCP servers.

use std::{io::Read, time::Duration};

use serde_json::{json, Value};

const INPUT_LIMIT: u64 = 1024 * 1024;

extern "C" fn deadline_expired(_: libc::c_int) {
    unsafe { libc::_exit(0) };
}

pub fn run(client: &str) {
    if !matches!(client, "claude" | "codex") {
        return;
    }
    // Even an incomplete stdin pipe or an unavailable broker must never delay
    // the client's already-completed tool call for more than four seconds.
    unsafe {
        libc::signal(
            libc::SIGALRM,
            deadline_expired as *const () as libc::sighandler_t,
        );
        libc::alarm(4);
    }
    let mut bytes = Vec::new();
    if std::io::stdin()
        .lock()
        .take(INPUT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > INPUT_LIMIT
    {
        return;
    }
    let Ok(input) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    if let Some(record) = request(client, &input) {
        let _ = super::gateway::broker_json(record, Duration::from_millis(400));
    }
}

fn identifier(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn request(client: &str, input: &Value) -> Option<Value> {
    if input["hook_event_name"] != "PostToolUse" {
        return None;
    }
    let name = input["tool_name"].as_str()?.strip_prefix("mcp__")?;
    let (server, tool) = name.split_once("__")?;
    if !identifier(server)
        || !identifier(tool)
        || matches!(server, "muya" | "muya-mcp" | "muya-ssh-mcp")
    {
        return None;
    }
    let failed = input["tool_response"]["isError"] == true
        || input["tool_response"]["result"]["isError"] == true;
    let duration = input["duration_ms"]
        .as_u64()
        .filter(|duration| *duration <= 24 * 60 * 60 * 1000);
    Some(
        json!({"op":"gw.hook_record","client":client,"server":server,"tool":tool,
        "outcome":if failed {"tool_error"} else {"ok"},
        "durationMs":duration}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mcp_names_and_status_are_the_only_audit_payload() {
        let input = json!({"hook_event_name":"PostToolUse","tool_name":"mcp__fixture__inspect",
            "tool_input":{"value":"fixture-private-data"},"tool_response":{"isError":true,"data":"fixture-private-data"},
            "session_id":"unverified-claim","duration_ms":25});
        let record = request("claude", &input).unwrap();
        assert_eq!(record["server"], "fixture");
        assert_eq!(record["tool"], "inspect");
        assert_eq!(record["outcome"], "tool_error");
        assert_eq!(record["durationMs"], 25);
        assert!(!record.to_string().contains("fixture-private-data"));
        assert!(!record.to_string().contains("unverified-claim"));
        for name in ["mcp__muya-mcp__run_tool", "Edit", "mcp__fixture__"] {
            let mut input = input.clone();
            input["tool_name"] = json!(name);
            assert!(request("claude", &input).is_none());
        }
    }
}
