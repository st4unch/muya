//! Wire and cache types of the inventory. No field can hold a config value (PRD D3).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Item {
    pub id: String,
    pub tool: String,
    pub kind: String,
    pub name: String,
    pub origin: String,
    pub plugin_id: String,
    pub root: String,
    pub state: String,
    pub root_states: BTreeMap<String, String>,
    pub stale: bool,
    pub source_id: String,
    pub source_path: String,
    pub transport: String,
    pub command: String,
    pub url_host: String,
    pub event: String,
    pub matcher: String,
    pub handler_type: String,
    pub script: String,
    pub mcp_server: String,
    pub mcp_tool: String,
    pub plugin_scope: String,
    pub diagnostics: Vec<String>,
    pub file: String,
    pub description: String,
}

/// How a plugin's default state is known (PRD D19), kept raw so the post-pass can decide.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginRaw {
    pub key: String,
    pub id: String,
    pub name: String,
    pub scope: String,
    pub project: String,
    pub synced: bool,
    pub required: bool,
    pub marketplace: String,
    /// "" none consulted, "ok", "unreadable".
    pub catalog: String,
    pub catalog_default: Option<bool>,
    pub manifest_default: Option<bool>,
    pub install_path: String,
}

/// A scanner row before state resolution. It has no `state` or `rootStates` (PRD D10).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Raw {
    pub tool: String,
    pub kind: String,
    pub name: String,
    pub origin: String,
    pub plugin_id: String,
    pub plugin_key: String,
    pub root: String,
    pub source_id: String,
    pub source_path: String,
    pub transport: String,
    pub command: String,
    pub url_host: String,
    pub event: String,
    pub matcher: String,
    pub handler_type: String,
    pub script: String,
    pub mcp_server: String,
    pub mcp_tool: String,
    pub plugin_scope: String,
    pub diagnostics: Vec<String>,
    pub file: String,
    pub description: String,
    pub pos: u32,
    pub stale: bool,
    /// A state that no rule overrides ("" = derive by rules).
    pub base: String,
    /// Absolute path of the script or exec-form program a hook handler names.
    pub script_path: String,
    /// Nearest-first rank of a parent-folder agent (0 = the root itself).
    pub depth: u32,
    pub disabled_flag: bool,
    pub plugin: Option<PluginRaw>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Warning {
    pub code: String,
    pub path: String,
    pub source: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SourceStatus {
    pub id: String,
    pub tool: String,
    pub path: String,
    pub root: String,
    pub status: String,
    pub code: String,
    pub scanned_at: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolStatus {
    pub tool: String,
    pub installed: bool,
    pub version: String,
    /// "found", "absent" or "timed-out".
    pub lookup: String,
    pub path: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Snapshot {
    pub version: u32,
    pub enabled: bool,
    pub state: String,
    pub refreshing: bool,
    pub generation: u64,
    pub scanned_at: u64,
    pub roots: Vec<String>,
    pub tools: Vec<ToolStatus>,
    pub sources: Vec<SourceStatus>,
    pub items: Vec<Item>,
    pub warnings: Vec<Warning>,
}

impl Snapshot {
    /// Everything that counts as content for the generation rule (D27): no timestamps.
    pub fn content_eq(&self, other: &Snapshot) -> bool {
        let strip = |s: &Snapshot| {
            let mut c = s.clone();
            c.scanned_at = 0;
            c.generation = 0;
            c.refreshing = false;
            for src in &mut c.sources {
                src.scanned_at = 0;
            }
            c
        };
        strip(self) == strip(other)
    }
}
