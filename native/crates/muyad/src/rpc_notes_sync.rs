//! `notes_sync.*` Rpc methods (plan P2 task 9). Operator only: sync decides which Macs receive the vault,
//! so an agent may neither read nor change it. Methods and parameters are listed in the plan.

use crate::rpc_bridge::Caller;
use crate::sync_host::SyncHost;
use muya_core::vault_sync::config::{Mode, Network};
use serde::Deserialize;
use serde_json::{Map, Value};

const SET_CONFIG_FIELDS: [&str; 6] = ["enabled", "mode", "network", "lan_discovery", "retention_days", "device_label"];
const MAX_LABEL: usize = 64;

#[derive(Deserialize)]
struct SetDevice {
    spki_hash: String,
    sync: bool,
    #[serde(default)]
    addrs: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct ConfirmDeletes {
    spki_hash: String,
    /// The delete count the status showed; a peer that now asks for more is held again.
    count: usize,
}

fn parse<T: serde::de::DeserializeOwned>(params: &str) -> Result<T, String> {
    serde_json::from_str(if params.trim().is_empty() { "{}" } else { params }).map_err(|e| format!("bad parameters: {e}"))
}

fn field<T: serde::de::DeserializeOwned>(v: &Value, name: &str) -> Result<T, String> {
    serde_json::from_value(v.clone()).map_err(|e| format!("bad parameters: {name}: {e}"))
}

/// Only the fields in `SET_CONFIG_FIELDS`; what is not named stays as it is. The vault binding is the host's alone.
fn set_config(host: &SyncHost, params: &str) -> Result<Value, String> {
    let given: Map<String, Value> = parse(params)?;
    if let Some(unknown) = given.keys().find(|k| !SET_CONFIG_FIELDS.contains(&k.as_str())) {
        return Err(format!("bad parameters: unknown field {unknown}"));
    }
    let mut cfg = host.config();
    for (name, v) in &given {
        match name.as_str() {
            "enabled" => cfg.enabled = field(v, name)?,
            "mode" => cfg.mode = field::<Mode>(v, name)?,
            "network" => cfg.network = field::<Option<Network>>(v, name)?,
            "lan_discovery" => cfg.lan_discovery = field(v, name)?,
            "retention_days" => cfg.retention_days = field(v, name)?,
            "device_label" => {
                let label: String = field(v, name)?;
                if label.trim().is_empty() || label.chars().count() > MAX_LABEL {
                    return Err(format!("device_label must be 1 to {MAX_LABEL} characters"));
                }
                cfg.device_label = label;
            }
            _ => unreachable!("checked against SET_CONFIG_FIELDS"),
        }
    }
    host.set_config(cfg)?;
    Ok(Value::Null)
}

fn enc<T: serde::Serialize>(v: &T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| format!("encode: {e}"))
}

/// `None` = not ours.
pub fn call(host: &SyncHost, method: &str, caller: Caller, params: &str) -> Option<Result<Value, String>> {
    if !method.starts_with("notes_sync.") {
        return None;
    }
    if caller != Caller::Operator {
        return Some(Err(format!("BadRequest: {method} is app-only")));
    }
    let r = match method {
        "notes_sync.status" => enc(&host.status()),
        "notes_sync.set_config" => set_config(host, params),
        "notes_sync.devices" => enc(&host.status().devices),
        "notes_sync.set_device" => parse::<SetDevice>(params).and_then(|p| host.set_device(&p.spki_hash, p.sync, p.addrs)).map(|()| Value::Null),
        "notes_sync.sync_now" => host.sync_now().map(|()| Value::Null),
        "notes_sync.conflicts" => enc(&host.conflicts()),
        "notes_sync.confirm_deletes" => parse::<ConfirmDeletes>(params).and_then(|p| host.confirm_deletes(&p.spki_hash, p.count)).map(|()| Value::Null),
        "notes_sync.app_active" => {
            host.app_active();
            Ok(Value::Null)
        }
        _ => return None,
    };
    Some(r)
}
