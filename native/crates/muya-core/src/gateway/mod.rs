//! The gateway's broker side (PRD docs/prd-mcp-gateway.md §6.1, §7.2): the `gw.record` op, which turns what the
//! sidecar reports about one meta-tool call into one audit line. Everything here is best effort: a record that
//! cannot be written is answered `recorded:false` and never fails the call it describes. The broker's `gw.` branch
//! only hands the request line over; the other `gw.` ops are reserved and answered by the broker's own
//! `unknown op` arm, so their answer never depends on the SSH config.

pub mod audit;

use serde_json::{json, Map, Value};

const VIA: [&str; 3] = ["search_tools", "describe_tool", "run_tool"];
const CLIENT: [&str; 3] = ["claude", "codex", "unknown"];
const OUTCOME: [&str; 6] = ["ok", "tool_error", "protocol_error", "not_found", "invalid_arguments", "server_unavailable"];
const JSON_TYPES: [&str; 6] = ["string", "number", "boolean", "array", "object", "null"];
const MAX_SUMMARY: usize = 64;
const MAX_ID: usize = 128;
const MAX_UNKNOWN: u64 = 1024;

fn one_of(v: &Value, known: &[&str]) -> String {
    match v.as_str() {
        Some(s) if known.contains(&s) => s.to_string(),
        _ => "unknown".into(),
    }
}

/// A name the audit may hold: what the MCP specification allows in a tool name, 1 to 64 characters.
fn is_name(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// The id reduced to the characters a tool name may carry, at most 128 of them.
fn clean_id(v: &Value) -> String {
    v.as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(MAX_ID)
        .collect()
}

/// `argsSummary`: for each entry whose key is a plain name and whose value is an object with a known `type`,
/// `{type, len?}` and nothing else. No value of the caller's survives.
fn clean_summary(v: &Value) -> Value {
    let mut out = Map::new();
    if let Some(map) = v.as_object() {
        for (k, entry) in map {
            if out.len() >= MAX_SUMMARY {
                break;
            }
            let Some(ty) = entry.get("type").and_then(Value::as_str).filter(|t| JSON_TYPES.contains(t)) else { continue };
            if !is_name(k) {
                continue;
            }
            let mut e = Map::new();
            e.insert("type".into(), json!(ty));
            if let Some(len) = entry.get("len").and_then(Value::as_u64) {
                e.insert("len".into(), json!(len));
            }
            out.insert(k.clone(), Value::Object(e));
        }
    }
    Value::Object(out)
}

fn clean_mismatch(v: &Value) -> Value {
    let names: Vec<Value> = v
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).filter(|s| is_name(s)).take(MAX_SUMMARY).map(|s| json!(s)).collect())
        .unwrap_or_default();
    Value::Array(names)
}

/// One audit record from a `gw.record` request: whitelisted fields only, each re-checked. `session` is what the
/// broker bound to the peer, never a field of the request.
pub fn sanitize(req: &Value, session: &str, ts: &str) -> Value {
    let id = clean_id(&req["id"]);
    let tool = id.split_once('.').map(|(_, t)| t.to_string()).unwrap_or_default();
    let duration = req["durationMs"].as_u64().or_else(|| req["durationMs"].as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)).unwrap_or(0);
    let unknown = req["unknownArgCount"].as_u64().filter(|n| *n <= MAX_UNKNOWN).unwrap_or(0);
    json!({
        "v": 1,
        "ts": ts,
        "session": session,
        "sessionVerified": !session.is_empty(),
        "client": one_of(&req["client"], &CLIENT),
        "server": "muya",
        "tool": tool,
        "via": one_of(&req["via"], &VIA),
        "decision": "allow",
        "outcome": one_of(&req["outcome"], &OUTCOME),
        "durationMs": duration,
        "argsSummary": clean_summary(&req["argsSummary"]),
        "unknownArgCount": unknown,
        "schemaMismatch": clean_mismatch(&req["schemaMismatch"]),
    })
}

/// The broker's `gw.` branch lands here with the raw request line and the verified caller. `Some(line)` is the
/// answer; `None` means the op is not one this module implements, and the broker answers it as an unknown op.
pub async fn handle(op: &str, line: &str, caller: &str) -> Option<String> {
    if op != "gw.record" {
        return None;
    }
    let req: Value = serde_json::from_str(line).unwrap_or(Value::Null);
    let session = caller.to_string();
    // File I/O stays off the async path: the broker's other connections are never held up by a slow disk.
    let recorded = tokio::task::spawn_blocking(move || audit::record_now(&req, &session)).await.unwrap_or(false);
    Some(json!({ "ok": true, "recorded": recorded }).to_string())
}
