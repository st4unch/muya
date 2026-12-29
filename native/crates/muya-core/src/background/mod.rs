//! Background agents: workers that run without a terminal and stay reachable while they work
//! (docs/prd-background-agents.md). One adapter per engine; this file holds what they share.
pub mod claude;
pub mod crew;
pub mod crew_run;
pub mod handed;
pub(crate) mod lineage;
pub mod manager;
pub mod model_proxy;
pub mod models;
pub mod notice;
pub(crate) mod notice_reply;
pub mod pi;
pub mod roles;
pub mod sandbox;
mod pi_node;
pub mod pi_setup;
pub mod provider_import;
pub mod provider_test;
pub mod providers;
pub mod tools;
pub mod usage;
pub mod worker;
pub(crate) mod waits;

use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use serde_json::Value;

/// Characters that show nothing or turn the reading order (Unicode "format", fillers and variation selectors).
fn unseen(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{890}'..='\u{891}' | '\u{8e2}'
        | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{110bd}'
        | '\u{110cd}' | '\u{13430}'..='\u{1345f}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

/// Text of an agent or an engine as it is stored and shown: one line, no control or format characters, cut.
pub(crate) fn shown(text: &str, max: usize) -> String {
    let visible: String = text.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !c.is_control() && !unseen(*c)).collect();
    let line = visible.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(max).collect::<String>().trim_end().to_string()
}

/// The first way to tell the session that started something: Claude's channel. `false`: it does not listen, and nothing was sent.
pub fn tell(owner: &str, kind: &str, name: &str, text: &str) -> bool {
    crate::broker::push_channel(owner, &serde_json::json!({"content": text, "meta": {"kind": kind, "from": name}}))
}

/// Whose end a caller waits for right now, by id: that caller gets the answer and needs no message.
#[derive(Default)]
struct Awaited(Mutex<Vec<String>>);

impl Awaited {
    fn list(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn has(&self, id: &str) -> bool {
        self.list().iter().any(|i| i == id)
    }

    fn wait(&self, id: &str) -> Waiter<'_> {
        self.list().push(id.into());
        Waiter(self, id.into())
    }
}

struct Waiter<'a>(&'a Awaited, String);

impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        let mut l = self.0.list();
        if let Some(i) = l.iter().position(|i| *i == self.1) {
            l.remove(i);
        }
    }
}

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
    /// The engine refused the run's model.
    #[serde(skip)]
    pub refused_model: bool,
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
