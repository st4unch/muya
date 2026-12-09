//! What one source scan returns and the raw facts a resolution pass needs from it.

use super::model::{Raw, Warning};
use super::read::Ctx;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ProjectFacts {
    pub disabled_servers: Vec<String>,
    pub enabled_mcpjson: Vec<String>,
    pub disabled_mcpjson: Vec<String>,
    pub enable_all: Option<bool>,
}

/// Names a settings level (or `~/.claude.json`) lists under each key. Never a value.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Facts {
    pub enabled_plugins: BTreeMap<String, bool>,
    /// name -> true when the override is `off`.
    pub skill_overrides: BTreeMap<String, bool>,
    pub enabled_mcpjson: Vec<String>,
    pub disabled_mcpjson: Vec<String>,
    pub enable_all: Option<bool>,
    pub sync_plugins: Option<bool>,
    pub sync_skills: Option<bool>,
    pub policy: bool,
    /// `managed-mcp.json` exists.
    pub present: bool,
    pub projects: BTreeMap<String, ProjectFacts>,
}

impl Facts {
    pub fn merge(&mut self, other: Facts) {
        self.enabled_plugins.extend(other.enabled_plugins);
        self.skill_overrides.extend(other.skill_overrides);
        self.enabled_mcpjson.extend(other.enabled_mcpjson);
        self.disabled_mcpjson.extend(other.disabled_mcpjson);
        self.enable_all = other.enable_all.or(self.enable_all);
        self.sync_plugins = other.sync_plugins.or(self.sync_plugins);
        self.sync_skills = other.sync_skills.or(self.sync_skills);
        self.policy |= other.policy;
        self.present |= other.present;
        self.projects.extend(other.projects);
    }
}

#[derive(Default)]
pub struct Out {
    pub rows: Vec<Raw>,
    pub facts: Facts,
    pub status: String,
    pub code: String,
    pub warnings: Vec<Warning>,
    pub touched: Vec<PathBuf>,
}

impl Out {
    pub fn new() -> Out {
        Out {
            status: "ok".into(),
            ..Out::default()
        }
    }
    pub fn finish(mut self, ctx: Ctx) -> Out {
        self.warnings = ctx.warnings;
        self.touched = ctx.touched;
        self
    }
}

/// A source's raw result as cached: rows without resolved state, raw facts, fingerprint.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct SourceResult {
    pub id: String,
    pub tool: String,
    pub path: String,
    pub root: String,
    pub status: String,
    pub code: String,
    pub scanned_at: u64,
    pub fingerprint: BTreeMap<String, String>,
    pub rows: Vec<Raw>,
    pub facts: Facts,
    pub warnings: Vec<Warning>,
    /// The rows of the last successful CLI call (PRD D18).
    pub last_good: Option<Vec<Raw>>,
}

impl SourceResult {
    pub fn key(&self) -> String {
        format!("{}|{}", self.id, self.root)
    }
}
