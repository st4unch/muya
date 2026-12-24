//! `model_provider_propose` and `model_provider_list` (docs/prd-agent-model-providers.md §7.2): only for an agent in a
//! tab of this daemon. A background agent is stopped before this (`background::tools`).

use super::*;

/// What the app shows a notification for.
pub(super) const PROPOSED_EVENT: &str = "muya://model-provider-proposed";

pub(super) async fn handle<H: BrokerHost>(host: &H, op: &str, line: &str, pid: Option<i32>) -> String {
    // A session the registry knows is not enough: it may run outside Muya or in another daemon's tab.
    let tab = match pid.filter(|p| *p > 1) {
        Some(peer) => live_tab(host, peer).await,
        None => None,
    };
    let Some(tab) = tab else {
        return err_resp(format!("UNVERIFIED_CALLER: {}", unverified_caller_error(op)));
    };
    let Some(providers) = host.background().and_then(|m| m.providers()).cloned() else {
        return err_resp("Model providers are not available here.");
    };
    let args = serde_json::from_str::<Value>(line).ok().and_then(|mut v| v.get_mut("arguments").map(Value::take)).filter(|a| !a.is_null()).unwrap_or_else(|| json!({}));
    if op == "model_provider_list" {
        if args.as_object().is_none_or(|a| !a.is_empty()) {
            return err_resp("BAD_FIELD: model_provider_list takes no arguments.");
        }
        // It reads the vault.
        let mut all = blocking(|| providers.agent_list());
        all["ok"] = json!(true);
        return all.to_string();
    }
    let (session, label) = (tab.session, tab.tab.name);
    match tokio::task::spawn_blocking(move || providers.propose(&args, &session, &label)).await {
        Ok(Ok(made)) => {
            if made.news {
                // With no app attached there is nobody to tell; the proposal waits in the Configuration area.
                let _ = host.emit(PROPOSED_EVENT, json!({"id": made.id, "name": made.name, "session": made.session, "approvalNeeded": true}));
            }
            json!({"ok": true, "id": made.id, "status": "pending"}).to_string()
        }
        Ok(Err(e)) => err_resp(e),
        Err(_) => err_resp("The proposal could not be stored."),
    }
}
