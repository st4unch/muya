//! The gateway's broker side. Model search ranks candidates through `gw.rerank`.
//! Audit records arrive through `gw.record` after the sidecar has replied. Reserved
//! operations fall through to the broker's unknown-op response.

pub mod audit;
pub mod downstream;
pub mod rerank;

use crate::background::waits::{self, Refused};
use serde_json::{json, Map, Value};

const VIA: [&str; 5] = ["search_tools", "describe_tool", "run_tool", "set_reply_format", "test"];
const DECISION: [&str; 3] = ["allow", "approved", "deny"];
const CLIENT: [&str; 3] = ["claude", "codex", "unknown"];
const OUTCOME: [&str; 18] = ["ok", "tool_error", "protocol_error", "not_found", "invalid_arguments", "server_unavailable", "server_disabled", "auth_required", "vault_locked", "timeout", "output_truncated", "egress_blocked", "auth_expired", "oauth_client_required", "tool_disabled", "approval_denied", "approval_timeout", "transport_error"];
const JSON_TYPES: [&str; 6] = ["string", "number", "boolean", "array", "object", "null"];
const MAX_SUMMARY: usize = 64;
const MAX_ID: usize = 128;
const MAX_UNKNOWN: u64 = 1024;

fn one_of_or(v: &Value, known: &[&str], fallback: &str) -> String {
    match v.as_str() {
        Some(s) if known.contains(&s) => s.to_string(),
        _ => fallback.into(),
    }
}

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
    // Keep the old cleanup for legacy dotted audit records, but never repair a malformed inner id.
    let legacy = clean_id(&req["id"]);
    let raw = req["id"].as_str().unwrap_or("");
    let (server, tool) = muya_tool_catalog::split_id(raw)
        .or_else(|| (!raw.contains("::")).then(|| muya_tool_catalog::split_id(&legacy)).flatten())
        .unwrap_or(("muya", ""));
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
        "decision": one_of_or(&req["decision"], &DECISION, "allow"),
        "outcome": one_of(&req["outcome"], &OUTCOME),
        "durationMs": duration,
        "argsSummary": clean_summary(&req["argsSummary"]),
        "unknownArgCount": unknown,
        "schemaMismatch": clean_mismatch(&req["schemaMismatch"]),
    });
    // The tool an alias stands for, when the call went through an alias.
    let canonical = clean_id(&req["canonicalTool"]);
    if server != "muya" && !canonical.is_empty() {
        record["canonicalTool"] = json!(canonical);
    }
    if server != "muya" {
        if let Some(bytes) = req["resultBytes"].as_u64().filter(|bytes| *bytes <= 1024 * 1024) {
            record["resultBytes"] = json!(bytes);
        }
    }
    record
}

/// The broker's `gw.` branch lands here with the raw request line and the verified caller. `Some(line)` is the
/// answer; `None` means the op is not one this module implements, and the broker answers it as an unknown op.
pub async fn handle<H: crate::broker::BrokerHost>(host: &H, op: &str, line: &str, caller: &str, peer: Option<i32>, guest: Option<&crate::background::tools::Guest>) -> Option<String> {
    if op == "gw.set_reply_format" {
        use crate::app_prefs::{app_prefs_update, ReplyFormat};

        let request = serde_json::from_str::<Value>(line).unwrap_or(Value::Null);
        let Some(format) = request["format"].as_str().and_then(ReplyFormat::parse) else {
            return Some(json!({"ok":false,"error":"format must be \"toon\" or \"json\""}).to_string());
        };
        let saved = tokio::task::spawn_blocking(move || app_prefs_update(|prefs| {
            prefs.mcp_reply_format = format;
            Ok(())
        })).await;
        return Some(match saved {
            Ok(Ok(())) => json!({"ok":true, "format":format}),
            _ => json!({"ok":false, "error":"Could not save the MCP reply format."}),
        }.to_string());
    }
    if op == "gw.rerank" {
        let request = serde_json::from_str(line).unwrap_or(Value::Null);
        return Some(rerank::rerank(&request, peer, host.gateway().map(|gateway| gateway.entries()).unwrap_or_default()).await.to_string());
    }
    if matches!(op, "gw.search" | "gw.search_inside" | "gw.describe" | "gw.run" | "gw.client_tools" | "gw.client_run") {
        // Older test hosts and other embedders never enabled a downstream gateway.
        let gateway = host.gateway()?;
        let request: Value = serde_json::from_str(line).unwrap_or(Value::Null);
        let id = request["id"].as_str().unwrap_or("");
        let background = host.background().map(|m| m.as_ref()).zip(guest);
        let reply = match op {
            "gw.search" => Ok(gateway.search(request["query"].as_str().unwrap_or(""), request["limit"].as_u64().unwrap_or(5).clamp(1, 10) as usize)),
            "gw.search_inside" => Ok(gateway.search_inside(request["query"].as_str().unwrap_or(""), &downstream::BrokerVault(host), caller, background).await),
            "gw.describe" => match muya_tool_catalog::parse_id(id) {
                Some(muya_tool_catalog::ToolId::Inner(server, inner)) => gateway.describe_inside(server, inner, &downstream::BrokerVault(host), caller, background).await,
                _ => gateway.describe(id),
            },
            "gw.client_tools" => gateway.client_tools(id, &downstream::BrokerVault(host)).await,
            _ => {
                let audited = gateway.run_for(id, request.get("arguments").unwrap_or(&json!({})), &downstream::BrokerVault(host), op == "gw.client_run", caller, background).await;
                // What the sidecar needs for the audit record; it removes this before the agent sees the reply.
                let mut reply = audited.result.unwrap_or_else(store_refusal);
                reply["muyaAudit"] = json!({"canonicalTool": audited.canonical, "decision": audited.decision, "id": audited.id});
                Ok(reply)
            }
        };
        return Some(reply.unwrap_or_else(store_refusal).to_string());
    }
    if matches!(op, "gw.mcp_add" | "gw.mcp_list" | "gw.mcp_remove" | "gw.mcp_update") {
        return Some(mcp_servers(host, op, line, caller).await);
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

/// Every `vault_locked` of a run or a describe is made where the store is asked, before the call goes out.
fn store_refusal(error: downstream::Failure) -> Value {
    if error.kind == "vault_locked" {
        waits::refuse(Refused::Locked);
    }
    error.reply()
}

fn failed(error: downstream::Failure) -> String {
    json!({"ok": false, "error": error.message, "kind": error.kind}).to_string()
}

/// `mcp_add_server` / `mcp_list_servers` / `mcp_remove_server`: an agent manages the servers it gave the gateway.
/// `caller` is the session the broker tied the peer to; an unverified caller (empty) is refused before anything
/// is read. No reply carries a credential: a secret is only ever a name checked against the vault.
async fn mcp_servers<H: crate::broker::BrokerHost>(host: &H, op: &str, line: &str, caller: &str) -> String {
    use downstream::{BrokerVault, Failure};
    let tool = match op {
        "gw.mcp_add" => "mcp_add_server",
        "gw.mcp_remove" => "mcp_remove_server",
        "gw.mcp_update" => "mcp_update_server",
        _ => "mcp_list_servers",
    };
    if caller.is_empty() {
        return json!({"ok": false, "error": crate::broker::unverified_caller_error(tool)}).to_string();
    }
    let Some(gateway) = host.gateway().cloned() else {
        return failed(Failure::new("server_unavailable", "The MCP gateway is not available."));
    };
    let request: Value = serde_json::from_str(line).unwrap_or(Value::Null);
    let args = request.get("arguments").cloned().unwrap_or_else(|| json!({}));
        let exists = |name: &str| -> downstream::Result<bool> {
            if !host.vault_is_unlocked() {
                waits::refuse(Refused::Locked);
                return Err(Failure::new("vault_locked", "The Password Store is locked: ask the operator to unlock it in Muya, then try again."));
            }
            host.vault_list_meta()
                .map(|metas| metas.iter().any(|m| m.label == name))
                .map_err(|_| Failure::new("server_unavailable", "Could not read the vault."))
        };
    match op {
        "gw.mcp_update" => {
            let name = args["name"].as_str().unwrap_or("").trim().to_string();
            match gateway.agent_update_server(&name, &args, caller, &BrokerVault(host), &exists).await {
                Ok(server) => json!({"ok": true, "server": server}).to_string(),
                Err(error) => failed(error),
            }
        }
        "gw.mcp_list" => json!({"ok": true, "servers": gateway.agent_list()["servers"]}).to_string(),
        "gw.mcp_remove" => {
            let name = args["name"].as_str().unwrap_or("").trim().to_string();
            match gateway.agent_remove_server(&name, caller) {
                Ok(()) => json!({"ok": true, "removed": name}).to_string(),
                Err(error) => failed(error),
            }
        }
        _ => {
            let definition = match downstream::agent_definition(&args, &exists) {
                Ok(definition) => definition,
                Err(error) => {
                    gateway.audit_agent(tool, args["name"].as_str().unwrap_or(""), caller, error.kind, "");
                    return failed(error);
                }
            };
            match gateway.agent_add_server(definition, caller).await {
                Ok(server) => json!({"ok": true, "server": server}).to_string(),
                Err(error) => failed(error),
            }
        }
    }
}
