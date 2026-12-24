//! Background agents: workers that run without a terminal and stay reachable while they work
//! (docs/prd-background-agents.md). One adapter per engine; this file holds what they share.
pub mod claude;
pub(crate) mod lineage;
pub mod manager;
pub mod model_proxy;
pub mod pi;
pub mod roles;
pub mod sandbox;
pub mod pi_setup;
pub mod provider_import;
pub mod provider_test;
pub mod providers;
pub mod tools;
pub mod usage;
pub mod worker;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Starting,
    Working,
    /// At least one permission question is open.
    Waiting,
    Idle,
    Closed,
    Failed,
}

/// One open permission question. `id` is the engine's own request id: an answer names it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Ask {
    pub id: String,
    pub tool: String,
    pub description: String,
    pub input: Value,
}

/// What an agent may do without the operator (docs/prd-background-agents.md, rule 6).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Permission {
    /// Claude: its permission checks bypassed. Pi: free inside a sandbox, a question to leave it.
    #[default]
    Auto,
    /// No sandbox and no questions of Muya's.
    Bypass,
    /// A question before every change.
    Ask,
}

/// What the models read and wrote for an agent. `cached` is the part of `read` that came from the prompt cache.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub read: u64,
    pub cached: u64,
    pub written: u64,
}

impl std::ops::Add for Tokens {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self { read: self.read + o.read, cached: self.cached + o.cached, written: self.written + o.written }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub session_id: String,
    pub state: State,
    pub asks: Vec<Ask>,
    pub last_reply: String,
    /// Messages sent that the agent has not read yet.
    pub unread: usize,
    /// Which credential the engine says it uses ("none" = the Claude plan sign-in).
    pub key_source: String,
    /// At least one message was read, so the conversation can be reopened.
    pub has_history: bool,
    pub error: Option<String>,
    /// Used since this process started.
    pub tokens: Tokens,
}

/// Told that a worker changed by itself.
pub type Notify = std::sync::Arc<dyn Fn() + Send + Sync>;
