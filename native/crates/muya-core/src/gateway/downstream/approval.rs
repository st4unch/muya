//! "Ask every time": a call to a tool whose policy says `ask` waits here for the operator. One approval is
//! bound to the exact request (server, canonical tool and effective arguments, by hash) and is used once.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::oneshot;

use super::policy::{sensitive_name, SECRET_MARK};
use super::{config, Failure, Gateway, Result};

pub const WAIT: Duration = Duration::from_secs(45);
const MAX_PENDING: usize = 32;
const MASK: &str = "••••";

/// A call that waits for the operator. `arguments` is the masked preview, never the real values.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingCall {
    pub id: String,
    pub server: String,
    pub tool: String,
    pub alias: String,
    pub session: String,
    pub arguments: Value,
    pub hash: String,
    pub expires_at: String,
}

pub struct Pending {
    pub call: PendingCall,
    tx: Option<oneshot::Sender<bool>>,
}

/// Removes the entry however the waiting call ends (answer, timeout, or the caller going away).
struct Waiting {
    gateway: Arc<Gateway>,
    id: String,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if let Ok(mut state) = self.gateway.state.lock() {
            state.pending.remove(&self.id);
        }
    }
}

/// JSON with every object's keys in sorted order, so the same arguments always give the same text.
pub fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let items: Vec<String> = keys
                .into_iter()
                .map(|k| format!("{}:{}", Value::String(k.clone()), canonical(&map[k])))
                .collect();
            format!("{{{}}}", items.join(","))
        }
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        other => other.to_string(),
    }
}

/// What the approval is bound to.
pub fn request_hash(server: &str, tool: &str, arguments: &Value) -> String {
    config::digest(format!("{server}\n{tool}\n{}", canonical(arguments)).as_bytes())
}

fn looks_secret(text: &str) -> bool {
    const PREFIXES: [&str; 9] = [
        "sk-",
        "ghp_",
        "gho_",
        "github_pat_",
        "xox",
        "AKIA",
        "eyJ",
        "Bearer ",
        "-----BEGIN",
    ];
    if text.contains(SECRET_MARK) || PREFIXES.iter().any(|p| text.starts_with(p)) {
        return true;
    }
    text.len() >= 32
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && text.bytes().any(|b| b.is_ascii_digit())
        && text.bytes().any(|b| b.is_ascii_alphabetic())
}

fn mask_in(value: &Value, hide: bool, depth: usize) -> Value {
    if hide && !value.is_null() {
        return json!(MASK);
    }
    if depth > 6 {
        return json!("…");
    }
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .take(64)
                .map(|(k, v)| (k.clone(), mask_in(v, sensitive_name(k), depth + 1)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .take(32)
                .map(|v| mask_in(v, false, depth + 1))
                .collect(),
        ),
        Value::String(text) if looks_secret(text) => json!(MASK),
        Value::String(text) if text.chars().count() > 200 => {
            json!(format!("{}…", text.chars().take(200).collect::<String>()))
        }
        other => other.clone(),
    }
}

/// The arguments for the operator's eyes: values under credential-like keys and secret-looking text hidden.
pub fn mask(arguments: &Value) -> Value {
    mask_in(arguments, false, 0)
}

fn random_id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

impl Gateway {
    /// How long a call waits for the operator. Tests shorten it.
    pub fn set_approval_wait(&self, wait: Duration) {
        self.approval_ms
            .store(wait.as_millis().max(1) as u64, Ordering::Relaxed);
    }

    pub fn approval_wait(&self) -> Duration {
        Duration::from_millis(self.approval_ms.load(Ordering::Relaxed))
    }

    pub fn calls_pending(&self) -> Value {
        let state = self.state.lock().unwrap();
        let mut calls: Vec<&PendingCall> = state.pending.values().map(|p| &p.call).collect();
        calls.sort_by(|a, b| {
            a.expires_at
                .cmp(&b.expires_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        json!({"calls": calls})
    }

    /// The operator's answer. It counts only for the request it was shown: the hash must match.
    pub fn call_decide(&self, id: &str, hash: &str, allow: bool) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let Some(pending) = state.pending.get_mut(id) else {
            return Err(Failure::new(
                "not_found",
                "This call is no longer waiting: it was answered or it expired.",
            ));
        };
        if pending.call.hash != hash {
            return Err(Failure::new(
                "hash_mismatch",
                "The call changed after it was shown. Review it again.",
            ));
        }
        let Some(tx) = pending.tx.take() else {
            return Err(Failure::new("not_found", "This call was already answered."));
        };
        state.pending.remove(id);
        let _ = tx.send(allow);
        Ok(())
    }

    /// Park the call and wait for the operator: `Ok` only on an explicit allow, once.
    pub(super) async fn await_approval(
        self: &Arc<Self>,
        server: &str,
        tool: &str,
        alias: Option<&str>,
        arguments: &Value,
        session: &str,
    ) -> Result<()> {
        let wait = self.approval_wait();
        let (tx, rx) = oneshot::channel();
        let call = PendingCall {
            id: random_id(),
            server: server.to_owned(),
            tool: tool.to_owned(),
            alias: alias.unwrap_or_default().to_owned(),
            session: session.to_owned(),
            arguments: mask(arguments),
            hash: request_hash(server, tool, arguments),
            expires_at: (chrono::Utc::now() + chrono::Duration::from_std(wait).unwrap_or_default())
                .to_rfc3339(),
        };
        let id = call.id.clone();
        {
            let mut state = self.state.lock().unwrap();
            if state.pending.len() >= MAX_PENDING {
                return Err(Failure::new(
                    "approval_denied",
                    "Too many calls are already waiting for the operator.",
                ));
            }
            state
                .pending
                .insert(id.clone(), Pending { call, tx: Some(tx) });
        }
        let _waiting = Waiting {
            gateway: self.clone(),
            id: id.clone(),
        };
        (self.emit)(
            "muya://gateway-call-pending",
            json!({"id": id, "server": server, "tool": tool}),
        );
        let (decision, outcome) = match tokio::time::timeout(wait, rx).await {
            Ok(Ok(true)) => ("allow", Ok(())),
            Ok(Ok(false)) | Ok(Err(_)) => (
                "deny",
                Err(Failure::new("approval_denied", format!("The operator denied this call to {server}.{tool} in Muya."))),
            ),
            Err(_) => (
                "timeout",
                Err(Failure::new(
                    "approval_timeout",
                    format!("The operator did not answer in time: {server}.{tool} was not called. Ask the operator, then try again."),
                )),
            ),
        };
        (self.emit)(
            "muya://gateway-call-resolved",
            json!({"id": id, "server": server, "tool": tool, "decision": decision}),
        );
        outcome
    }
}
