//! `model_provider_propose` and `background_agent_models` (docs/prd-agent-model-providers.md §7.2,
//! docs/prd-autonomous-model-providers.md §7): for an agent in a tab of this daemon, and the first also for a background
//! agent that was given Password Store entries (`background::tools` stops all others before this).

use super::*;
use crate::background::provider_test::Added;
use crate::background::providers::Adder;

/// What the app shows a notification for.
pub(super) const PROPOSED_EVENT: &str = "muya://model-provider-proposed";
const ADDED_EVENT: &str = "muya://model-provider-added";
const ATTEMPT_EVENT: &str = "muya://model-provider-attempt";

pub(super) async fn handle<H: BrokerHost>(host: &H, op: &str, line: &str, pid: Option<i32>, guest: Option<&crate::background::tools::Guest>) -> String {
    let args = serde_json::from_str::<Value>(line).ok().and_then(|mut v| v.get_mut("arguments").map(Value::take)).filter(|a| !a.is_null()).unwrap_or_else(|| json!({}));
    if let Some(g) = guest {
        if op != "model_provider_propose" || g.list.is_none() {
            return err_resp("FORBIDDEN: a background agent cannot list model providers.");
        }
        return add(host, args, Adder { owner: g.owner.clone(), label: g.name.clone(), caller: g.caller(), list: g.list.clone() }).await;
    }
    // A session the registry knows is not enough: it may run outside Muya or in another daemon's tab.
    let tab = match pid.filter(|p| *p > 1) {
        Some(peer) => live_tab(host, peer).await,
        None => None,
    };
    let Some(tab) = tab else {
        return err_resp(format!("UNVERIFIED_CALLER: {}", unverified_caller_error(op)));
    };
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
        return match tokio::task::spawn_blocking(move || m.agent_models(&engine, &tab.session)).await {
            Ok(mut all) => {
                all["ok"] = json!(true);
                all.to_string()
            }
            Err(_) => err_resp("The model list could not be read."),
        };
    }
    add(host, args, Adder { owner: tab.session.clone(), label: tab.tab.name, caller: tab.session, list: None }).await
}

async fn add<H: BrokerHost>(host: &H, args: Value, who: Adder) -> String {
    let Some(tester) = host.background().and_then(|m| m.tester()) else {
        return err_resp("Model providers are not available here.");
    };
    let label = crate::background::shown(&who.label, 64);
    // The check waits for the server.
    let made = match tokio::task::spawn_blocking(move || tester.add(&args, &who)).await {
        Ok(Ok(made)) => made,
        Ok(Err(e)) => return err_resp(e),
        Err(_) => return err_resp("The provider could not be checked. Nothing was stored."),
    };
    // With no app attached there is nobody to tell; the Configuration area shows what was added.
    match made {
        Added::Pending(p) => {
            if p.news {
                let _ = host.emit(PROPOSED_EVENT, json!({"id": p.id, "name": p.name, "session": p.session, "approvalNeeded": true}));
            }
            json!({"ok": true, "id": p.id, "status": "pending"}).to_string()
        }
        Added::Ready { id, name, models, server, news } => {
            if news {
                let _ = host.emit(ADDED_EVENT, json!({"id": id, "name": name, "session": label, "server": server}));
            }
            json!({"ok": true, "status": "ready", "id": id, "models": models}).to_string()
        }
        Added::Choose(all) => json!({"ok": true, "status": "choose_models", "available": all}).to_string(),
        Added::Failed { name, checks, server, news } => {
            if news {
                let _ = host.emit(ATTEMPT_EVENT, json!({"name": name, "session": label, "server": server}));
            }
            json!({"ok": true, "status": "failed", "checks": checks}).to_string()
        }
    }
}
