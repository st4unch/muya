//! The gateway's broker side. Model search ranks candidates through `gw.rerank`.
//! Audit records arrive through `gw.record` after the sidecar has replied. Reserved
//! operations fall through to the broker's unknown-op response.

pub mod audit;
pub mod downstream;
pub mod rerank;

use serde_json::{json, Map, Value};

const VIA: [&str; 3] = ["search_tools", "describe_tool", "run_tool"];
const CLIENT: [&str; 3] = ["claude", "codex", "unknown"];
const OUTCOME: [&str; 14] = ["ok", "tool_error", "protocol_error", "not_found", "invalid_arguments", "server_unavailable", "server_disabled", "auth_required", "vault_locked", "timeout", "output_truncated", "egress_blocked", "auth_expired", "oauth_client_required"];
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
    let server = id.split_once('.').map(|(server, _)| server).filter(|s| is_name(s)).unwrap_or("muya");
    let tool = id.split_once('.').map(|(_, t)| t.to_string()).unwrap_or_default();
    let duration = req["durationMs"].as_u64().or_else(|| req["durationMs"].as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)).unwrap_or(0);
    let unknown = req["unknownArgCount"].as_u64().filter(|n| *n <= MAX_UNKNOWN).unwrap_or(0);
    let mut record = json!({
        "v": 1,
        "ts": ts,
        "session": session,
        "sessionVerified": !session.is_empty(),
        "client": one_of(&req["client"], &CLIENT),
        "server": server,
        "tool": tool,
        "via": one_of(&req["via"], &VIA),
        "decision": "allow",
        "outcome": one_of(&req["outcome"], &OUTCOME),
        "durationMs": duration,
        "argsSummary": clean_summary(&req["argsSummary"]),
        "unknownArgCount": unknown,
        "schemaMismatch": clean_mismatch(&req["schemaMismatch"]),
    });
    if server != "muya" {
        if let Some(bytes) = req["resultBytes"].as_u64().filter(|bytes| *bytes <= 1024 * 1024) {
            record["resultBytes"] = json!(bytes);
        }
    }
    record
}

/// The broker's `gw.` branch lands here with the raw request line and the verified caller. `Some(line)` is the
/// answer; `None` means the op is not one this module implements, and the broker answers it as an unknown op.
pub async fn handle<H: crate::broker::BrokerHost>(host: &H, op: &str, line: &str, caller: &str, peer: Option<i32>) -> Option<String> {
    if op == "gw.rerank" {
        let request = serde_json::from_str(line).unwrap_or(Value::Null);
        return Some(rerank::rerank(&request, peer, host.gateway().map(|gateway| gateway.entries()).unwrap_or_default()).await.to_string());
    }
    if matches!(op, "gw.search" | "gw.describe" | "gw.run" | "gw.client_tools" | "gw.client_run") {
        // Older test hosts and other embedders never enabled a downstream gateway.
        let gateway = host.gateway()?;
        let request: Value = serde_json::from_str(line).unwrap_or(Value::Null);
        let id = request["id"].as_str().unwrap_or("");
        let reply = match op {
            "gw.search" => Ok(gateway.search(request["query"].as_str().unwrap_or(""), request["limit"].as_u64().unwrap_or(5).clamp(1, 10) as usize)),
            "gw.describe" => gateway.describe(id),
            "gw.client_tools" => gateway.client_tools(id, &downstream::BrokerVault(host)).await,
            _ => gateway.run(id, request.get("arguments").unwrap_or(&json!({})), &downstream::BrokerVault(host), op == "gw.client_run").await,
        };
        return Some(reply.unwrap_or_else(downstream::Failure::reply).to_string());
    }
    if op == "gw.hook_record" {
        let gateway = host.gateway()?.clone();
        let req = serde_json::from_str(line).unwrap_or(Value::Null);
        let caller = caller.to_owned();
        let recorded = tokio::task::spawn_blocking(move || gateway.record_client_hook(&req, &caller))
            .await
            .unwrap_or(false);
        return Some(json!({"ok":true,"recorded":recorded}).to_string());
    }
    if op != "gw.record" {
        return None;
    }
    let req: Value = serde_json::from_str(line).unwrap_or(Value::Null);
    let session = caller.to_string();
    let search = rerank::take_audit(&req, peer);
    // File I/O stays off the async path: the broker's other connections are never held up by a slow disk.
    let recorded = tokio::task::spawn_blocking(move || audit::record_now(&req, &session, search)).await.unwrap_or(false);
    Some(json!({ "ok": true, "recorded": recorded }).to_string())
}
