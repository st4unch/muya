//! `model_provider_propose` and `background_agent_models` (docs/prd-agent-model-providers.md §7.2): only for an agent in a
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
    let args = serde_json::from_str::<Value>(line).ok().and_then(|mut v| v.get_mut("arguments").map(Value::take)).filter(|a| !a.is_null()).unwrap_or_else(|| json!({}));
    if op == "background_agent_models" {
        let engine = match args.as_object().map(|a| (a.len(), a.get("engine"))) {
            Some((0, _)) => Some(""),
            Some((1, Some(e))) => e.as_str().filter(|e| ["claude", "pi"].contains(e)),
            _ => None,
        };
        let Some(engine) = engine.map(str::to_string) else {
            return err_resp("BAD_FIELD: background_agent_models takes only `engine`, \"claude\" or \"pi\".");
        };
        let Some(m) = host.background().cloned() else {
            return err_resp("Background agents are not available here.");
        };
        // It starts the engines and reads the vault.
        return match tokio::task::spawn_blocking(move || m.agent_models(&engine)).await {
            Ok(mut all) => {
                all["ok"] = json!(true);
                all.to_string()
            }
            Err(_) => err_resp("The model list could not be read."),
        };
    }
    let Some(providers) = host.background().and_then(|m| m.providers()).cloned() else {
        return err_resp("Model providers are not available here.");
    };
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
