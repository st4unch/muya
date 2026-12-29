//! Custom model providers (docs/prd-agent-model-providers.md §6, §7.1, §9): the records in `agent-config.json`, their
//! keys in the vault map `model_providers`, the states between the two, and the grant a run gets.
//!
//! Lock order: this module's lock, then the vault's or the proxy's.

use super::model_proxy::{header_allowed, Api, Auth, End, Grant, ModelProxy, Network, ShellProxy, Target};
use super::provider_test::TestReq;
use crate::credstore::{self, CredStore, Destination, ModelSecret, LOCKED_MSG};
use crate::fsutil::atomic_write;
use crate::gateway::audit::record_model_provider;
use crate::gateway::downstream::remote::{credential_param, denied, network_here, private_address};
use gateway_http::Url;
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
#[cfg(test)]
use std::time::Duration;
use std::time::Instant;
use zeroize::Zeroizing;

#[path = "providers_agent.rs"]
mod agent;
pub use agent::{Proposed, MAX_WAITING, MAX_WAITING_PER_SESSION};
#[path = "providers_add.rs"]
mod add;
pub use add::{Adder, MAX_ADDED};
pub(super) use add::{Plan, Planned};

const SCHEMA: u64 = 1;
const MAX_PROVIDERS: usize = 64;
const MAX_MODELS: usize = 64;
const MAX_HEADERS: usize = 16;
const MAX_ENV_NAMES: usize = 64;
const MAX_NAME: usize = 64;
const MAX_URL: usize = 4096;
const MAX_KEY: usize = 8 << 10;
const MAX_TOKENS_LIMIT: u64 = 10_000_000;
const PROPOSAL_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const NEWER: &str = "These settings were made by a newer Muya, so nothing can be changed here.";
const OTHER_SESSION: &str = "This provider was added by another session. The operator can release it with \"Use for all agents\" in Agents › Configuration.";
const STUCK: &str = "The settings file cannot be read or moved aside, so nothing can be changed here.";

const APIS: [&str; 3] = ["openai-completions", "openai-responses", "anthropic-messages"];
const AUTHS: [&str; 3] = ["bearer", "x-api-key", "none"];
const NETWORKS: [&str; 2] = ["auto", "direct"];
const SOURCES: [&str; 5] = ["manual", "codex", "opencode", "claude", "agent"];

/// The settings of §7.5: a name, its format(s) and the values it may have. An empty list is a yes/no.
const COMPAT: [(&str, &[&str], &[&str]); 19] = [
    ("supportsStore", &["openai-completions"], &[]),
    ("supportsDeveloperRole", &["openai-completions", "openai-responses"], &[]),
    ("supportsReasoningEffort", &["openai-completions"], &[]),
    ("maxTokensField", &["openai-completions"], &["max_tokens", "max_completion_tokens"]),
    ("supportsUsageInStreaming", &["openai-completions"], &[]),
    ("supportsFinishReason", &["openai-completions"], &[]),
    ("supportsStrictMode", &["openai-completions"], &[]),
    ("cacheControlFormat", &["openai-completions"], &["anthropic"]),
    ("requiresToolResultName", &["openai-completions"], &[]),
    ("requiresAssistantAfterToolResult", &["openai-completions"], &[]),
    ("requiresNonNullAssistantContent", &["openai-completions"], &[]),
    ("requiresToolsWithToolHistory", &["openai-completions"], &[]),
    ("requiresThinkingAsText", &["openai-completions"], &[]),
    ("requiresReasoningContentOnAssistantMessages", &["openai-completions"], &[]),
    ("thinkingFormat", &["openai-completions"], &["openai", "openrouter", "deepseek", "zai", "qwen", "qwen-chat-template"]),
    ("supportsLongCacheRetention", &["openai-responses", "anthropic-messages"], &[]),
    ("supportsMaxOutputTokens", &["openai-responses"], &[]),
    ("promptCacheKeyMode", &["openai-responses"], &["auto"]),
    ("supportsEagerToolInputStreaming", &["anthropic-messages"], &[]),
];
const COMPAT_ANTHROPIC: [&str; 3] = ["supportsTemperature", "supportsCacheControlOnTools", "forceAdaptiveThinking"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub name: String,
    pub context_window: u64,
    pub max_tokens: u64,
    pub reasoning: bool,
    pub images: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProposedBy {
    pub session: String,
    pub at: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The verified identity of that session; `session` is only its tab's name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    /// Changes of the waiting proposal so far; stored, so that a restart does not start the count again.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub changes: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AddedBy {
    /// The session whose agents may use it until it is shared; empty = the operator started the agent.
    pub owner: String,
    /// The name shown.
    pub session: String,
    pub at: u64,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

impl ProposedBy {
    fn audit_session(&self) -> &str {
        if self.by.is_empty() { &self.session } else { &self.by }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Approval {
    Pending,
    #[default]
    Approved,
}

/// One record of `agent-config.json`. No secret is ever in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub approval: Approval,
    pub enabled: bool,
    pub api: String,
    pub base_url: String,
    pub auth: String,
    #[serde(default)]
    pub header_names: Vec<String>,
    pub network: String,
    #[serde(default)]
    pub plain_http: bool,
    #[serde(default)]
    pub models: Vec<Model>,
    #[serde(default)]
    pub compat: Map<String, Value>,
    #[serde(default)]
    pub env_names: Vec<String>,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_by: Option<ProposedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_test: Option<Value>,
    /// An agent added it on its own (docs/prd-autonomous-model-providers.md §6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by: Option<AddedBy>,
    /// The operator released a provider of an agent for everyone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    /// The Password Store entry a proposal names; only while it waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_secret: Option<String>,
    /// A vault entry was written for it: a missing one then reads as lost, not as never entered. No secret.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub key_stored: bool,
    pub created_at: u64,
    pub changed_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Saved {
    schema: u64,
    providers: Vec<Provider>,
    pi_default_model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    default_tools: Option<Vec<String>>,
    default_lost: bool,
    claude_user_sign_in: bool,
    /// When the page last showed what agents added.
    #[serde(skip_serializing_if = "is_never")]
    agents_add_seen_at: u64,
    /// Removed providers whose vault entry could not be deleted then; done at the next unlock.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    keys_to_delete: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ModelIn {
    id: String,
    name: Option<String>,
    context_window: Option<u64>,
    max_tokens: Option<u64>,
    reasoning: Option<bool>,
    images: Option<bool>,
}

/// The record fields of a request; an edit names only what changes.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Patch {
    name: Option<String>,
    api: Option<String>,
    base_url: Option<String>,
    auth: Option<String>,
    header_names: Option<Vec<String>>,
    network: Option<String>,
    plain_http: Option<bool>,
    enabled: Option<bool>,
    models: Option<Vec<ModelIn>>,
    compat: Option<Map<String, Value>>,
    env_names: Option<Vec<String>>,
    source: Option<String>,
}

/// `save` and `approve`. No `Debug`: it holds the key.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SaveReq {
    pub id: Option<String>,
    shown: Option<String>,
    provider: Patch,
    key: Option<Zeroizing<String>>,
    key_from: Option<String>,
    headers: BTreeMap<String, Zeroizing<String>>,
    keep_while_locked: Option<bool>,
    close_agents: bool,
    place: Option<String>,
    /// A check of exactly this record (`background.config.check`).
    check_id: Option<String>,
}

fn is_never(n: &u64) -> bool {
    *n == 0
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct IdReq {
    pub id: String,
    pub close_agents: bool,
    pub on: bool,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GetReq {
    /// From the open page: what agents added is on the screen.
    pub seen: bool,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DefaultReq {
    pub model: String,
}

/// What the provider test works with. It holds no secret: those are in the grant.
pub(super) struct Trial {
    pub grant: Grant,
    /// The record as tested; `id` is the one of the grant, temporary for a draft.
    pub provider: Provider,
    /// The record that gets the outcome, with the `rev` that was tested; None for a draft.
    pub saved: Option<(String, String)>,
    /// Login variables the Pi of this test does not get, beside those of the saved providers.
    pub hidden: Vec<String>,
}

#[derive(Default, Deserialize)]
pub struct ClaudeSignInReq {
    pub on: bool,
}

/// The setting "Default model for Pi".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultModel {
    /// `<provider id>/<model id>`, also when its provider or model is gone.
    Custom(String),
    ChatGpt,
    /// The settings could not be read, so it is not known what the default was.
    Lost,
}

/// Never removed from Pi's environment.
const KEPT_ENV: [&str; 7] = ["PATH", "HOME", "TMPDIR", "USER", "SHELL", "LANG", "NODE_EXTRA_CA_CERTS"];
/// The variables of Muya and of Pi itself: no provider names them and none is removed from a run.
const OWN_ENV: [&str; 2] = ["MUYA_", "PI_"];

fn own_env(name: &str) -> bool {
    OWN_ENV.iter().any(|p| name.starts_with(p))
}

fn kept_env(name: &str) -> bool {
    own_env(name) || KEPT_ENV.contains(&name)
}
const MIN_SECRET: usize = 8;

impl std::fmt::Debug for Providers {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Providers")
    }
}

/// Pi's `compat` of a provider: every setting of §7.5 written out, because Pi cannot guess from `muya.invalid`.
fn compat_of(p: &Provider) -> Map<String, Value> {
    let start = match p.api.as_str() {
        "openai-responses" => json!({"supportsDeveloperRole": true, "supportsLongCacheRetention": false, "supportsMaxOutputTokens": true, "promptCacheKeyMode": "auto"}),
        "anthropic-messages" => json!({"supportsLongCacheRetention": false, "supportsEagerToolInputStreaming": p.base_url.starts_with("https://api.anthropic.com"),
            "supportsTemperature": true, "supportsCacheControlOnTools": true, "forceAdaptiveThinking": false}),
        _ => json!({"supportsStore": false, "supportsDeveloperRole": false, "supportsReasoningEffort": false, "maxTokensField": "max_tokens",
            "supportsUsageInStreaming": true, "supportsFinishReason": true, "supportsStrictMode": false, "requiresToolResultName": false,
            "requiresAssistantAfterToolResult": false, "requiresNonNullAssistantContent": false, "requiresToolsWithToolHistory": false,
            "requiresThinkingAsText": false, "requiresReasoningContentOnAssistantMessages": false, "thinkingFormat": "openai"}),
    };
    let mut all = start.as_object().cloned().unwrap_or_default();
    all.extend(p.compat.clone());
    all
}

/// The agents that use a provider. The manager implements it. Neither is called with this module's lock held, so that
/// a Lock of the operator never waits for the manager; the manager does not hold its own lock when it calls in here.
pub trait Runs: Send + Sync {
    /// Names of the running agents.
    fn using(&self, provider: &str) -> Vec<String>;
    /// Closes them; their access has ended when this returns.
    fn close(&self, provider: &str);
}

/// Why a custom model cannot run now (§7.7); `text` is the sentence for the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    Locked,
    Disabled,
    Pending,
    NeedsKey,
    ChangedOutside,
    Missing,
    Unavailable,
    /// An agent of another session added it.
    OtherSession,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub state: Refused,
    pub text: String,
}

pub struct Config {
    pub state_dir: PathBuf,
    pub audit_dir: PathBuf,
    pub vault: Arc<CredStore>,
    pub proxy: Arc<ModelProxy>,
    /// The HTTP proxy settings of the login shell, asked at each grant.
    pub shell: Box<dyn Fn() -> ShellProxy + Send + Sync>,
    /// The login environment, which Pi's starts from.
    pub login: Box<dyn Fn() -> Vec<(String, String)> + Send + Sync>,
    /// How Claude Code is signed in (`claude::connection`).
    pub claude: Box<dyn Fn() -> Value + Send + Sync>,
    /// Told after every change, with no lock held.
    pub changed: Box<dyn Fn() + Send + Sync>,
}

struct Inner {
    saved: Saved,
    /// Why nothing can be changed.
    read_only: Option<&'static str>,
    /// Keys of providers with "Keep usable while the Password Store is locked", from an unlock until §9 forgets them.
    held: HashMap<String, ModelSecret>,
    /// Keys of providers that were added while the store was locked, until the next unlock writes them.
    waiting: HashMap<String, ModelSecret>,
    /// Counts the operator's Locks, so that what began before one does not end after it.
    locks: u64,
    /// The mode as the vault last said it.
    adds: bool,
    /// Checks of the app that passed or failed, for the save that follows.
    checked: HashMap<String, add::Checked>,
    /// Tests of a draft that use a stored key: the temporary id and whose key it is, so that what ends one ends both.
    borrowed: HashMap<String, String>,
    /// When each session last changed a waiting proposal (`propose`).
    changed_proposals: HashMap<String, Instant>,
    /// Lets a test move that clock.
    #[cfg(test)]
    skew: Duration,
}

pub struct Providers {
    changes: std::sync::atomic::AtomicU64,
    cfg: Config,
    file: PathBuf,
    runs: OnceLock<Arc<dyn Runs>>,
    inner: Mutex<Inner>,
    handed: super::handed::Handed,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Vault {
    Missing,
    Locked,
    Unlocked,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn fail(code: &str, sentence: impl std::fmt::Display) -> String {
    format!("{code}: {sentence}")
}

fn bad(field: &str, why: impl std::fmt::Display) -> String {
    fail("BAD_FIELD", format_args!("\"{field}\" {why}"))
}

fn vault_locked() -> String {
    fail("VAULT_LOCKED", LOCKED_MSG)
}

/// The stored and compared form of an address (§6): scheme and host in lower case, host in ASCII, no default port, no
/// trailing `/`, no user, password or fragment, the query kept.
pub fn normal_url(raw: &str) -> Result<String, &'static str> {
    if raw.len() > MAX_URL {
        return Err("is too long.");
    }
    let url = Url::parse(raw.trim()).map_err(|_| "is not a web address.")?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("must start with http:// or https://.");
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not contain a user name or a password.");
    }
    if url.fragment().is_some() {
        return Err("must not contain a part after \"#\".");
    }
    let host = url.host_str().ok_or("needs a host.")?;
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    let query = url.query().map(|q| format!("?{q}")).unwrap_or_default();
    Ok(format!("{}://{host}{port}{}{query}", url.scheme(), url.path().trim_end_matches('/')))
}

/// Scheme, host and port: what a stored key never follows away from.
fn origin(address: &str) -> Option<(String, String, u16)> {
    let url = Url::parse(address).ok()?;
    Some((url.scheme().into(), url.host_str()?.into(), url.port_or_known_default()?))
}

fn needs_secret(p: &Provider) -> bool {
    p.auth != "none" || !p.header_names.is_empty()
}

fn destination(p: &Provider) -> Destination {
    let mut header_names: Vec<String> = p.header_names.iter().map(|n| n.to_ascii_lowercase()).collect();
    header_names.sort();
    header_names.dedup();
    Destination {
        api: p.api.clone(),
        base_url: normal_url(&p.base_url).map(String::from).unwrap_or_else(|_| p.base_url.clone()),
        auth: p.auth.clone(),
        header_names,
        network: p.network.clone(),
        plain_http: p.plain_http,
    }
}

/// Whether the entry holds everything the destination asks for.
fn complete(e: &ModelSecret) -> bool {
    (e.destination.auth == "none" || e.key.is_some()) && e.destination.header_names.iter().all(|n| e.headers.contains_key(n))
}

fn id_form(id: &str) -> bool {
    let Some((slug, hex)) = id.strip_prefix("muya-").and_then(|r| r.rsplit_once('-')) else { return false };
    (1..=20).contains(&slug.len())
        && slug.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && hex.len() == 12
        && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn new_provider_id(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars().map(|c| c.to_ascii_lowercase()) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(20);
    let slug = slug.trim_end_matches('-');
    let slug = if slug.is_empty() { "provider" } else { slug };
    format!("muya-{slug}-{:012x}", rand::rng().random::<u64>() & 0xffff_ffff_ffff)
}

fn plain_text(text: &str, max: usize) -> bool {
    text.chars().count() <= max && !text.chars().any(char::is_control)
}

fn env_name(n: &str) -> bool {
    n.len() <= 128 && n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Every rule of a record that needs no network and no vault. `api_compat`: the compat fields of this format only.
fn check_record(p: &Provider, api_compat: bool) -> Result<(), String> {
    if !id_form(&p.id) {
        return Err(bad("id", "is not an id of Muya."));
    }
    if p.name.trim().is_empty() || !plain_text(&p.name, MAX_NAME) {
        return Err(bad("name", format_args!("needs 1 to {MAX_NAME} characters.")));
    }
    for (field, value, allowed) in [("api", &p.api, &APIS[..]), ("auth", &p.auth, &AUTHS), ("network", &p.network, &NETWORKS), ("source", &p.source, &SOURCES)] {
        if !allowed.contains(&value.as_str()) {
            return Err(bad(field, format_args!("is one of {}.", allowed.join(", "))));
        }
    }
    normal_url(&p.base_url).map_err(|why| bad("baseUrl", why))?;
    if p.header_names.len() > MAX_HEADERS {
        return Err(fail("LIMIT", format_args!("A provider has at most {MAX_HEADERS} headers.")));
    }
    if let Some(name) = p.header_names.iter().find(|n| !header_allowed(n, "x")) {
        return Err(bad("headerNames", format_args!("must not contain \"{}\".", name.escape_default())));
    }
    if p.models.len() > MAX_MODELS {
        return Err(fail("LIMIT", format_args!("A provider has at most {MAX_MODELS} models.")));
    }
    for (at, m) in p.models.iter().enumerate() {
        if let Some(c) = m.id.chars().find(|c| !(c.is_ascii_alphanumeric() || "-_.:/[]@".contains(*c))) {
            return Err(bad("models", format_args!("has a model name with the character {c:?}, which is not allowed.")));
        }
        if m.id.is_empty() || m.id.len() > 80 || m.id.starts_with('-') || p.id.len() + 1 + m.id.len() > 100 {
            return Err(bad("models", "has a model name that is empty, too long or starts with \"-\"."));
        }
        if p.models[..at].iter().any(|o| o.id == m.id) {
            return Err(bad("models", "names a model twice."));
        }
        if !plain_text(&m.name, 100) || [m.context_window, m.max_tokens].iter().any(|n| *n == 0 || *n > MAX_TOKENS_LIMIT) {
            return Err(bad("models", "has a name or a limit that is out of range."));
        }
    }
    for (key, value) in &p.compat {
        let fits = |api: &[&str]| !api_compat || api.contains(&p.api.as_str());
        let fine = match COMPAT.iter().find(|(name, ..)| name == key) {
            Some((_, api, [])) => fits(api) && value.is_boolean(),
            Some((_, api, values)) => fits(api) && value.as_str().is_some_and(|v| values.contains(&v)),
            None => COMPAT_ANTHROPIC.contains(&key.as_str()) && fits(&["anthropic-messages"]) && value.is_boolean(),
        };
        if !fine {
            return Err(bad("compat", format_args!("has a setting or value that this format does not have: \"{}\".", key.escape_default())));
        }
    }
    if p.env_names.len() > MAX_ENV_NAMES || !p.env_names.iter().all(|n| env_name(n)) {
        return Err(bad("envNames", "holds variable names only."));
    }
    if p.proposed_by.as_ref().is_some_and(|by| by.note.chars().count() > 200) {
        return Err(bad("note", "is at most 200 characters."));
    }
    Ok(())
}

fn rev(p: &Provider) -> String {
    // The outcome of a test is no change the operator has to look at again.
    let p = Provider { last_test: None, key_stored: false, ..p.clone() };
    let hash = Sha256::digest(serde_json::to_vec(&p).unwrap_or_default());
    hash.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// The record with the fields of a request applied, in the stored form.
fn patched(old: Option<&Provider>, patch: &Patch) -> Result<Provider, String> {
    let p = draft(old, patch)?;
    if p.models.is_empty() {
        return Err(bad("models", "needs at least one model."));
    }
    Ok(p)
}

/// The same, where a list of models is not there yet (`background.config.models`).
fn draft(old: Option<&Provider>, patch: &Patch) -> Result<Provider, String> {
    let now = now_ms();
    let mut p = old.cloned().unwrap_or_else(|| Provider {
        id: new_provider_id(patch.name.as_deref().unwrap_or_default()),
        name: String::new(),
        approval: Approval::Approved,
        enabled: true,
        api: String::new(),
        base_url: String::new(),
        auth: "bearer".into(),
        header_names: vec![],
        network: "auto".into(),
        plain_http: false,
        models: vec![],
        compat: Map::new(),
        env_names: vec![],
        source: "manual".into(),
        proposed_by: None,
        last_test: None,
        added_by: None,
        shared: false,
        suggested_secret: None,
        key_stored: false,
        created_at: now,
        changed_at: now,
    });
    let set = |to: &mut String, from: &Option<String>| {
        if let Some(v) = from {
            *to = v.trim().to_string();
        }
    };
    set(&mut p.name, &patch.name);
    set(&mut p.api, &patch.api);
    set(&mut p.base_url, &patch.base_url);
    set(&mut p.auth, &patch.auth);
    set(&mut p.network, &patch.network);
    set(&mut p.source, &patch.source);
    p.plain_http = patch.plain_http.unwrap_or(p.plain_http);
    p.enabled = patch.enabled.unwrap_or(p.enabled);
    if let Some(names) = &patch.header_names {
        p.header_names = names.iter().map(|n| n.trim().to_ascii_lowercase()).collect();
        p.header_names.sort();
        p.header_names.dedup();
    }
    if let Some(models) = &patch.models {
        p.models = models
            .iter()
            .map(|m| Model {
                id: m.id.clone(),
                name: m.name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| m.id.clone()),
                context_window: m.context_window.unwrap_or(128_000),
                max_tokens: m.max_tokens.unwrap_or(16_384),
                reasoning: m.reasoning.unwrap_or(false),
                images: m.images.unwrap_or(false),
            })
            .collect();
    }
    match &patch.compat {
        Some(compat) => p.compat = compat.clone(),
        // Settings of another format mean nothing here.
        None if old.is_some_and(|o| o.api != p.api) => p.compat.clear(),
        None => {}
    }
    if let Some(names) = &patch.env_names {
        // Here and not in `check_record`, so that a file that holds one is still read.
        if names.iter().any(|n| own_env(n)) {
            return Err(bad("envNames", "cannot name a variable of Muya or of Pi (MUYA_…, PI_…)."));
        }
        p.env_names = names.clone();
    }
    p.base_url = normal_url(&p.base_url).map_err(|why| bad("baseUrl", why))?;
    check_record(&p, true)?;
    Ok(p)
}

/// The rules of `save` for the record of an import draft; a list of models may still be empty.
pub(super) fn draft_check(provider: &Value) -> Result<(), ()> {
    let patch: Patch = serde_json::from_value(provider.clone()).map_err(|_| ())?;
    draft(None, &patch).map(|_| ()).map_err(|_| ())
}

/// The key and header values of a request, with `keyFrom` copied, as `save`, `approve` and the test take them.
fn typed_secrets(
    vault: &CredStore,
    new: &Provider,
    key: Option<Zeroizing<String>>,
    key_from: Option<String>,
    given: BTreeMap<String, Zeroizing<String>>,
) -> Result<(Option<Zeroizing<String>>, BTreeMap<String, Zeroizing<String>>), String> {
    let from = key_from.is_some();
    if from && key.is_some() {
        return Err(bad("keyFrom", "cannot be sent together with a key."));
    }
    let key = match key_from {
        Some(id) => {
            let value = credstore::secret_for_id(vault, &id).map_err(|_| vault_locked())?;
            Some(value.ok_or_else(|| fail("NOT_FOUND", "That Password Store entry no longer exists."))?)
        }
        None => key,
    };
    if let Some(key) = &key {
        if new.auth == "none" {
            return Err(bad("key", "is not used when the provider signs in with nothing."));
        }
        if key.is_empty() || key.len() > MAX_KEY || !header_allowed("x-key", key) {
            return Err(bad(if from { "keyFrom" } else { "key" }, "is empty, too long or has a character that cannot be sent."));
        }
    }
    let mut headers = BTreeMap::new();
    for (name, value) in given {
        let name = name.to_ascii_lowercase();
        if !new.header_names.contains(&name) || !header_allowed(&name, &value) {
            return Err(bad("headers", "has a name that is not in headerNames, or a value that is not allowed."));
        }
        headers.insert(name, value);
    }
    // With it, Muya's own proxy would route requests through a plan credential (§1.5).
    if key.iter().chain(headers.values()).any(|v| v.contains("sk-ant-oat")) {
        return Err(fail("SUBSCRIPTION_TOKEN", "This is the token of a Claude plan. Claude plans work through Claude Code only; use an API key."));
    }
    Ok((key, headers))
}

/// What a grant is given: the destination and secrets, and the names of the models.
fn target_of(p: &Provider, dest: Destination, secret: Option<ModelSecret>, shell_proxy: ShellProxy) -> Target {
    let secret = secret.unwrap_or_default();
    Target {
        provider: p.id.clone(),
        name: p.name.clone(),
        api: api_of(&dest.api),
        base_url: dest.base_url,
        auth: match dest.auth.as_str() {
            "bearer" => Auth::Bearer,
            "x-api-key" => Auth::XApiKey,
            _ => Auth::None,
        },
        key: secret.key.clone(),
        headers: dest.header_names.iter().filter_map(|n| Some((n.clone(), secret.headers.get(n)?.clone()))).collect(),
        models: p.models.iter().map(|m| m.id.clone()).collect(),
        network: if dest.network == "direct" { Network::Direct } else { Network::Auto },
        plain_http: dest.plain_http,
        shell_proxy,
    }
}

/// One entry of Pi's `models.json`.
pub(super) fn pi_entry(p: &Provider) -> Value {
    let input = |m: &Model| if m.images { json!(["text", "image"]) } else { json!(["text"]) };
    let models: Vec<Value> =
        p.models.iter().map(|m| json!({"id": m.id, "contextWindow": m.context_window, "maxTokens": m.max_tokens, "reasoning": m.reasoning, "input": input(m)})).collect();
    json!({"name": p.id, "baseUrl": format!("https://muya.invalid/m/{}", p.id), "api": p.api, "apiKey": "$MUYA_MODEL_RUN", "compat": compat_of(p), "models": models})
}

fn api_of(name: &str) -> Api {
    match name {
        "openai-responses" => Api::Responses,
        "anthropic-messages" => Api::Messages,
        _ => Api::Completions,
    }
}

impl Providers {
    /// Reads the file once; from then on this memory counts.
    pub fn open(cfg: Config) -> Arc<Self> {
        let file = cfg.state_dir.join("agent-config.json");
        let empty = || Saved { schema: SCHEMA, ..Default::default() };
        let (mut read_only, mut lost) = (None, false);
        let saved = match std::fs::read(&file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => empty(),
            read => {
                let bytes = read.unwrap_or_default();
                let schema = serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| v["schema"].as_u64());
                let parsed = serde_json::from_slice::<Saved>(&bytes).ok().filter(|s| {
                    s.schema == SCHEMA
                        && s.providers.iter().all(|p| check_record(p, false).is_ok())
                        && s.providers.iter().enumerate().all(|(i, p)| s.providers[..i].iter().all(|o| o.id != p.id))
                });
                match parsed {
                    Some(mut saved) => {
                        saved.default_tools = saved.default_tools.map(super::tools::clean_defaults);
                        // The list leads to deletions in the vault: only ids of Muya, and no more than there can be providers.
                        // A longer one is cut here; the entries of the ids cut off stay in the vault, unused.
                        let mut seen = HashSet::new();
                        saved.keys_to_delete.retain(|id| id_form(id) && seen.len() < MAX_PROVIDERS && seen.insert(id.clone()));
                        saved
                    }
                    None if schema.is_some_and(|n| n > SCHEMA) => {
                        read_only = Some(NEWER);
                        Saved { default_lost: true, ..empty() }
                    }
                    None => {
                        lost = true;
                        crate::debuglog::log("[background] the provider settings could not be read and were set aside");
                        // Never overwrite what could not be read.
                        read_only = std::fs::rename(&file, file.with_extension("json.unreadable")).err().map(|_| STUCK);
                        Saved { default_lost: true, ..empty() }
                    }
                }
            }
        };
        let handed = super::handed::Handed::new(cfg.vault.clone());
        let providers = Arc::new(Self { cfg, file, handed, changes: Default::default(), runs: OnceLock::new(), inner: Mutex::new(Inner { saved, read_only, held: HashMap::new(), waiting: HashMap::new(), locks: 0, adds: false, checked: HashMap::new(), borrowed: HashMap::new(), changed_proposals: HashMap::new(), #[cfg(test)] skew: Duration::ZERO }) });
        {
            let mut g = providers.lock();
            // Written at once: a second start must still know that the default is lost.
            if lost && g.read_only.is_none() {
                let _ = providers.write(&g.saved);
            }
            providers.prune(&mut g);
        }
        providers
    }

    /// Once, by the manager.
    pub fn set_runs(&self, runs: Arc<dyn Runs>) {
        let _ = self.runs.set(runs);
    }

    pub fn proxy(&self) -> &Arc<ModelProxy> {
        &self.cfg.proxy
    }

    fn using(&self, id: &str) -> Vec<String> {
        self.runs.get().map(|r| r.using(id)).unwrap_or_default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self, saved: &Saved) -> Result<(), String> {
        let bytes = serde_json::to_vec(saved).map_err(|e| e.to_string())?;
        atomic_write(&self.file, &bytes)
    }

    /// The file first, then the memory, so what is shown is what is kept.
    fn commit(&self, g: &mut Inner, next: Saved) -> Result<(), String> {
        if let Some(why) = g.read_only {
            return Err(fail("NEWER_FILE", why));
        }
        self.write(&next).map_err(|e| format!("The settings could not be saved ({e})."))?;
        g.saved = next;
        Ok(())
    }

    /// Proposals are kept for 7 days.
    fn prune(&self, g: &mut Inner) {
        let old = |p: &Provider| p.approval == Approval::Pending && now_ms().saturating_sub(p.proposed_by.as_ref().map_or(p.created_at, |b| b.at)) > PROPOSAL_MS;
        if g.read_only.is_none() && g.saved.providers.iter().any(old) {
            let mut next = g.saved.clone();
            next.keys_to_delete.extend(next.providers.iter().filter(|p| old(p) && p.key_stored).map(|p| p.id.clone()));
            next.providers.retain(|p| !old(p));
            if self.commit(g, next).is_ok() {
                self.delete_left_keys_if_unlocked(g);
            }
        }
    }

    fn vault_state(&self) -> Vault {
        match credstore::credstore_status(&self.cfg.vault) {
            Ok(s) if s.unlocked => Vault::Unlocked,
            Ok(s) if s.initialized => Vault::Locked,
            _ => Vault::Missing,
        }
    }

    fn entry(&self, id: &str) -> Option<ModelSecret> {
        credstore::model_secret(&self.cfg.vault, id).ok().flatten()
    }

    /// The record against its key: the destination and secrets a run would use, or why there are none.
    fn material(&self, g: &Inner, p: &Provider) -> Result<(Destination, Option<ModelSecret>), Refused> {
        let vault = self.vault_state();
        let entry = match vault {
            Vault::Unlocked => credstore::model_secret(&self.cfg.vault, &p.id).map_err(|_| Refused::Locked)?.or_else(|| g.waiting.get(&p.id).cloned()),
            Vault::Locked => g.held.get(&p.id).or_else(|| g.waiting.get(&p.id)).cloned(),
            Vault::Missing => None,
        };
        match entry {
            Some(e) if e.destination != destination(p) => Err(Refused::ChangedOutside),
            Some(e) if !complete(&e) => Err(Refused::NeedsKey),
            Some(e) => Ok((e.destination.clone(), Some(e))),
            None if !needs_secret(p) => Ok((destination(p), None)),
            // Its key was never written: no unlock brings it back.
            None if vault == Vault::Locked && p.added_by.is_some() && !p.key_stored => Err(Refused::NeedsKey),
            None if vault == Vault::Locked => Err(Refused::Locked),
            None => Err(Refused::NeedsKey),
        }
    }

    fn state(&self, g: &Inner, p: &Provider) -> &'static str {
        if p.approval == Approval::Pending {
            return "pending";
        }
        if !p.enabled {
            return "disabled";
        }
        match self.material(g, p) {
            Ok(_) => "ready",
            Err(Refused::ChangedOutside) => "changed_outside",
            Err(Refused::NeedsKey) => "needs_key",
            Err(_) => "locked",
        }
    }

    fn view_of(&self, g: &Inner, p: &Provider) -> Value {
        let mut v = serde_json::to_value(p).unwrap_or_default();
        v["rev"] = json!(rev(p));
        // Shown with the host in ASCII, so that look-alike letters cannot pass for another host; a file edited outside may not be.
        if let Ok(address) = normal_url(&p.base_url) {
            v["baseUrl"] = json!(address);
        }
        let state = self.state(g, p);
        v["state"] = json!(state);
        if let Some(fields) = v.as_object_mut() {
            fields.remove("keyStored");
        }
        if let Some(by) = v.get_mut("proposedBy").and_then(Value::as_object_mut) {
            by.remove("by");
            by.remove("changes");
        }
        if let Some(by) = v.get_mut("addedBy").and_then(Value::as_object_mut) {
            by.remove("owner");
        }
        if let Some(entry) = &p.suggested_secret {
            let named = credstore::list_meta(&self.cfg.vault).ok().and_then(|all| all.into_iter().find(|m| &m.id == entry)).map(|m| m.label);
            v["suggestedSecretName"] = json!(named);
            v["suggestedSecretWas"] = json!(credstore::name_before(&self.cfg.vault, entry));
        }
        if state == "needs_key" && p.key_stored && self.entry(&p.id).is_none() {
            v["keyLost"] = json!(true);
        }
        // Filled in by `fill_used`, once the lock is gone.
        v["usedBy"] = json!([]);
        // It lives in the vault, so it is unknown while that is locked.
        match self.vault_state() {
            Vault::Locked => {}
            _ => v["keepWhileLocked"] = json!(self.entry(&p.id).is_some_and(|e| e.keep_while_locked)),
        }
        v
    }

    fn default_state(g: &Inner) -> &'static str {
        if g.saved.default_lost {
            return "lost";
        }
        let found = g.saved.pi_default_model.split_once('/').is_none_or(|(id, model)| g.saved.providers.iter().any(|p| p.id == id && p.models.iter().any(|m| m.id == model)));
        if found { "ok" } else { "missing" }
    }

    /// Asks the manager, so never with this module's lock held.
    fn fill_used(&self, view: &mut Value) {
        let users = self.using(view["id"].as_str().unwrap_or_default());
        view["usedBy"] = json!(users);
    }

    /// `background.config.get`. `roles`: those with a saved built-in Pi model and no saved engine.
    pub fn get(&self, roles: Vec<Value>) -> Value {
        // Asked before the lock: it starts a program.
        let claude = (self.cfg.claude)();
        let mut g = self.lock();
        self.prune(&mut g);
        let adds = self.agents_add_now(&mut g);
        let account = claude["signedIn"] == true;
        // §7.9: `userSettings` means signed in only with the sign-in fields of the user's settings.
        let settings = !account && claude["userSettings"] == true;
        let mut sign_in = json!({"signedIn": account || settings, "source": if account { "account" } else if settings { "userSettings" } else { "none" }, "useUserSignIn": false});
        if let Some(host) = claude["host"].as_str().filter(|_| settings) {
            sign_in["host"] = json!(host);
        }
        let mut all = json!({
            "schema": SCHEMA,
            "readOnly": g.read_only,
            "vault": match self.vault_state() { Vault::Missing => "missing", Vault::Locked => "locked", Vault::Unlocked => "unlocked" },
            "piDefaultModel": g.saved.pi_default_model,
            "defaultTools": g.saved.default_tools,
            "defaultState": Self::default_state(&g),
            "rolesWithBuiltinModel": roles,
            "agentsAdd": adds,
            "agentsAddSeenAt": g.saved.agents_add_seen_at,
            "claude": sign_in,
            "providers": g.saved.providers.iter().map(|p| self.view_of(&g, p)).collect::<Vec<_>>(),
        });
        all["claude"]["useUserSignIn"] = json!(g.saved.claude_user_sign_in);
        drop(g);
        all["providers"].as_array_mut().into_iter().flatten().for_each(|v| self.fill_used(v));
        all
    }

    fn addresses(&self, address: &str) -> Option<Vec<IpAddr>> {
        let url = Url::parse(address).ok()?;
        let host = url.host_str()?.trim_matches(['[', ']']);
        if host.eq_ignore_ascii_case("localhost") {
            return Some(vec![IpAddr::from([127, 0, 0, 1])]);
        }
        host.parse().ok().map(|ip| vec![ip]).or_else(|| self.cfg.proxy.addresses(host))
    }

    /// The rules of `save` for a new or changed destination. Only `http://` needs the name looked up.
    fn check_address(&self, p: &Provider) -> Result<(), String> {
        let url = Url::parse(&p.base_url).map_err(|_| bad("baseUrl", "is not a web address."))?;
        if url.query_pairs().any(|(name, _)| credential_param(&name)) {
            return Err(bad("baseUrl", "must not carry a credential in its query."));
        }
        let literal: Option<IpAddr> = url.host_str().and_then(|h| h.trim_matches(['[', ']']).parse().ok());
        if literal.is_some_and(denied) {
            return Err(bad("baseUrl", "is an address Muya never connects to."));
        }
        if url.scheme() != "http" {
            return Ok(());
        }
        let no_tick = || bad("plainHttp", "is needed to send over http:// inside your network.");
        match self.addresses(&p.base_url) {
            Some(found) if found.iter().all(|ip| ip.to_canonical().is_loopback()) => Ok(()),
            Some(found) if found.iter().all(|ip| private_address(*ip) && !denied(*ip)) => p.plain_http.then_some(()).ok_or_else(no_tick),
            Some(_) => Err(bad("baseUrl", "must use https:// for an address on the internet.")),
            // A VPN that is off: every connect checks again.
            None => p.plain_http.then_some(()).ok_or_else(no_tick),
        }
    }

    fn place_of(&self, address: &str) -> &'static str {
        self.addresses(address).map_or("unknown", |found| network_here(&found))
    }

    /// `background.config.import`: drafts from the other clients' settings; nothing is saved.
    pub fn import(&self) -> Value {
        let found = super::provider_import::import(&(self.cfg.login)());
        self.audit("import", "", &[], "", false);
        found
    }

    /// A check sends the key, so it needs what `save` and `approve` need: the record, and for one that is reviewed the
    /// place, are still what the operator was shown.
    pub(super) fn as_shown(&self, req: &TestReq) -> Result<(), String> {
        let Some(id) = &req.id else { return Ok(()) };
        let old = self.find(&self.lock(), id)?.clone();
        if req.shown.as_deref() != Some(rev(&old).as_str()) {
            return Err(changed_since());
        }
        let reviewed = old.approval == Approval::Pending || req.place.is_some();
        if reviewed && req.place.as_deref() != Some(self.place_of(&old.base_url)) {
            return Err(changed_since());
        }
        Ok(())
    }

    /// `background.config.place`.
    pub fn place(&self, id: &str) -> Result<Value, String> {
        let address = self.find(&self.lock(), id)?.base_url.clone();
        Ok(json!({ "place": self.place_of(&address) }))
    }

    fn find<'a>(&self, g: &'a Inner, id: &str) -> Result<&'a Provider, String> {
        g.saved.providers.iter().find(|p| p.id == id).ok_or_else(|| fail("NOT_FOUND", "That provider no longer exists."))
    }

    fn audit(&self, action: &str, id: &str, fields: &[&str], session: &str, key_from: bool) {
        record_model_provider(&self.cfg.audit_dir, action, id, fields, session, key_from);
    }

    /// How often something about the providers changed since this daemon started.
    pub fn changes(&self) -> u64 {
        self.changes.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn done(&self) {
        self.changes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        (self.cfg.changed)();
    }

    /// `background.config.save`.
    pub fn save(&self, req: SaveReq) -> Result<Value, String> {
        self.apply(req, false)
    }

    /// `background.config.approve`: the operator has reviewed the destination.
    pub fn approve(&self, req: SaveReq) -> Result<Value, String> {
        self.apply(req, true)
    }

    /// With the vault locked, nothing that a stored key belongs to may change (§7.1). Decided before any other rule.
    fn locked_out(vault: Vault, old: Option<&Provider>, new: &Provider, req: &SaveReq) -> bool {
        let secret = req.key.is_some() || req.key_from.is_some() || !req.headers.is_empty() || req.keep_while_locked.is_some();
        vault == Vault::Locked && old.is_some_and(|o| needs_secret(o) && (destination(o) != destination(new) || secret))
    }

    fn apply(&self, mut req: SaveReq, approve: bool) -> Result<Value, String> {
        // Lookups can take seconds, so they happen before the lock; `rev` shows whether the record moved meanwhile.
        let (early, shown_place) = {
            let old = {
                let mut g = self.lock();
                if let Some(why) = g.read_only {
                    return Err(fail("NEWER_FILE", why));
                }
                self.prune(&mut g);
                req.id.as_deref().map(|id| self.find(&g, id).cloned()).transpose()?
            };
            if let Some(old) = &old {
                if req.shown.as_deref() != Some(rev(old).as_str()) {
                    return Err(changed_since());
                }
            }
            if approve && old.is_none() {
                return Err(fail("NOT_FOUND", "That provider no longer exists."));
            }
            let new = patched(old.as_ref(), &req.provider)?;
            if Self::locked_out(self.vault_state(), old.as_ref(), &new, &req) {
                return Err(vault_locked());
            }
            if approve || old.as_ref().is_none_or(|o| destination(o) != destination(&new)) {
                self.check_address(&new)?;
            }
            let place = old.as_ref().filter(|_| approve).map(|o| self.place_of(&o.base_url));
            (new, place)
        };
        if approve && req.place.as_deref() != shown_place {
            return Err(changed_since());
        }
        let env = (self.cfg.login)();
        // Asked before the lock: a Lock of the operator must not wait for the manager.
        let users = req.id.as_deref().map(|id| self.using(id)).unwrap_or_default();
        credstore::refresh(&self.cfg.vault);

        let mut g = self.lock();
        let old = req.id.as_deref().map(|id| self.find(&g, id).cloned()).transpose()?;
        if old.as_ref().is_some_and(|o| req.shown.as_deref() != Some(rev(o).as_str())) {
            return Err(changed_since());
        }
        if !approve && old.as_ref().is_some_and(|o| o.approval == Approval::Pending) {
            return Err(fail("CHANGED", "This provider waits for your approval. Review and approve it."));
        }
        if old.is_none() && g.saved.providers.len() >= MAX_PROVIDERS {
            return Err(fail("LIMIT", format_args!("There can be at most {MAX_PROVIDERS} providers.")));
        }
        let mut new = early;
        if old.is_none() {
            while g.saved.providers.iter().any(|p| p.id == new.id) {
                new.id = new_provider_id(&new.name);
            }
        }
        let vault = self.vault_state();
        if Self::locked_out(vault, old.as_ref(), &new, &req) {
            return Err(vault_locked());
        }

        let key_from = req.key_from.is_some();
        let (key, headers) = typed_secrets(&self.cfg.vault, &new, req.key.take(), req.key_from.take(), std::mem::take(&mut req.headers))?;
        req.key = key;
        let key_given = req.key.is_some();

        let headers_given = !headers.is_empty();
        let old_dest = old.as_ref().map(destination);
        let new_dest = destination(&new);
        let dest_changed = old_dest.as_ref().is_some_and(|d| *d != new_dest);
        let secret_given = key_given || headers_given || req.keep_while_locked.is_some();

        // From what the vault holds to what it is to hold afterwards; None = the vault is not touched.
        let plan = |entry: Option<&ModelSecret>| -> Result<Option<Option<ModelSecret>>, String> {
            let full = (new.auth == "none" || key_given) && new.header_names.iter().all(|n| headers.contains_key(n));
            if let Some(e) = entry {
                if !full && origin(&e.destination.base_url) != origin(&new_dest.base_url) {
                    return Err(fail("KEY_REQUIRED", "The address changed. Enter the key and the header values again."));
                }
            }
            // The key of a provider that needs one is entered through the review, never by a bare save (§6, §7.1).
            let lacks = old.as_ref().is_some_and(|o| needs_secret(o)) && !entry.is_some_and(complete);
            if !approve && lacks && (key_given || headers_given) {
                return Err(fail("KEY_REQUIRED", "This provider has no key yet. Review it and enter the key there."));
            }
            // Only an approval or a whole new set of secrets may take over a destination that was changed outside.
            let outside = !approve && entry.is_some_and(|e| old_dest.as_ref() != Some(&e.destination));
            if outside && (dest_changed || secret_given) && !(full && needs_secret(&new)) {
                return Err(fail("CHANGED", "This provider was changed outside Muya. Review and approve it."));
            }
            if !(approve || dest_changed || secret_given || old.is_none()) {
                return Ok(None);
            }
            let next = needs_secret(&new).then(|| {
                let had = entry.cloned().unwrap_or_default();
                ModelSecret {
                    key: (new.auth != "none").then(|| req.key.clone().or(had.key)).flatten(),
                    headers: new.header_names.iter().filter_map(|n| Some((n.clone(), headers.get(n).or_else(|| had.headers.get(n)).cloned()?))).collect(),
                    destination: new_dest.clone(),
                    keep_while_locked: req.keep_while_locked.unwrap_or(had.keep_while_locked),
                    other: had.other,
                }
            });
            Ok(Some(next.filter(|e| e.key.is_some() || !e.headers.is_empty())))
        };
        let mut write = false;
        match vault {
            Vault::Locked => {
                let wants = needs_secret(&new) && (key_given || headers_given || req.keep_while_locked == Some(true));
                if wants {
                    return Err(vault_locked());
                }
            }
            Vault::Missing => {
                if needs_secret(&new) {
                    return Err(fail("VAULT_MISSING", "Set up the Password Store first. Without it only a provider without a key can be saved."));
                }
            }
            Vault::Unlocked => {
                let entry = credstore::model_secret(&self.cfg.vault, &new.id).map_err(|_| vault_locked())?;
                write = plan(entry.as_ref())?.is_some();
            }
        }

        // Address, format, header or key of a provider in use.
        let restarts = old.is_some() && (dest_changed || key_given || headers_given);
        if restarts && !users.is_empty() && !req.close_agents {
            return Err(in_use(&users));
        }

        // The vault first: a failed file write takes its entry back (§13). Planned again from the entry that is replaced, because
        // another copy of Muya may have saved since the checks above.
        let edited = match write {
            true => credstore::model_secret_edit(&self.cfg.vault, &new.id, plan).map_err(|e| format!("The key could not be saved ({e})."))??,
            false => None,
        };
        if approve {
            new.approval = Approval::Approved;
            new.suggested_secret = None;
        }
        // The operator has looked at it.
        new.shared |= new.added_by.is_some();
        if let Some(id) = &req.check_id {
            new.last_test = g.checked.remove(id).and_then(|c| c.outcome_for(&new));
        }
        if let Some(edited) = &edited {
            new.key_stored = edited.now.is_some();
        }
        // Later than before even within one millisecond, so that a second click has an old `rev`.
        new.changed_at = now_ms().max(old.as_ref().map_or(0, |o| o.changed_at + 1));
        let mut next = g.saved.clone();
        match next.providers.iter_mut().find(|p| p.id == new.id) {
            Some(slot) => *slot = new.clone(),
            None => next.providers.push(new.clone()),
        }
        if let Err(e) = self.commit(&mut g, next) {
            if let Some(edited) = edited {
                if let Err(undo) = credstore::model_secret_undo(&self.cfg.vault, &new.id, edited) {
                    crate::debuglog::log(&format!("[background] a vault entry without a provider was left: {undo}"));
                    // Kept in memory too: this file could not be written a moment ago.
                    g.saved.keys_to_delete.push(new.id.clone());
                    let next = g.saved.clone();
                    if self.commit(&mut g, next).is_ok() {
                        self.delete_left_keys_if_unlocked(&mut g);
                    }
                }
            }
            return Err(e);
        }
        // Only now that nothing can refuse the save, and still under the lock that every new grant needs. Switched off by an edit
        // counts like the switch.
        if old.as_ref().is_some_and(|o| o.enabled) && !new.enabled {
            self.end_of(&g, End::SwitchedOff, &new.id);
        }
        if restarts {
            self.end_of(&g, End::Over, &new.id);
        }
        if g.waiting.get(&new.id).is_some_and(|w| w.destination != new_dest) || !new.enabled {
            g.waiting.remove(&new.id);
        }
        // An edit forgets the held key; with the vault open it is held again as it is now.
        self.hold(&mut g, &new.id);
        self.scan(&mut g, &env);
        let new = self.find(&g, &new.id)?.clone();

        let fields = changed_fields(old.as_ref(), &new, key_given || key_from, secret_given);
        let session = new.proposed_by.as_ref().map(|b| b.audit_session()).unwrap_or_default();
        let action = if approve { "approve" } else if old.is_some() { "edit" } else { "add" };
        self.audit(action, &new.id, &fields, session, key_from);
        let mut view = self.view_of(&g, &new);
        drop(g);
        if restarts && !users.is_empty() {
            self.close_agents(&new.id);
        }
        self.fill_used(&mut view);
        self.done();
        Ok(json!({ "provider": view }))
    }

    /// `background.config.remove`.
    pub fn remove(&self, id: &str, close_agents: bool) -> Result<(), String> {
        self.delete(id, close_agents, "remove")
    }

    /// `background.config.reject`: a proposal is dropped.
    /// The name of a waiting proposal, who made it, and when.
    pub fn asked_by(&self, id: &str) -> Option<(String, String, u64)> {
        let g = self.lock();
        let p = self.find(&g, id).ok().filter(|p| p.approval == Approval::Pending)?;
        let by = p.proposed_by.as_ref()?;
        Some((p.name.clone(), by.by.clone(), by.at))
    }

    pub fn reject(&self, id: &str) -> Result<(), String> {
        if self.find(&self.lock(), id)?.approval != Approval::Pending {
            return Err(fail("NOT_FOUND", "There is no proposal with that id."));
        }
        self.delete(id, false, "reject")
    }

    fn close_agents(&self, id: &str) {
        if let Some(runs) = self.runs.get() {
            runs.close(id);
        }
    }

    fn delete(&self, id: &str, close_agents: bool, action: &str) -> Result<(), String> {
        let users = self.using(id);
        let mut g = self.lock();
        if let Some(why) = g.read_only {
            return Err(fail("NEWER_FILE", why));
        }
        let old = self.find(&g, id)?.clone();
        if !users.is_empty() && !close_agents {
            return Err(in_use(&users));
        }
        let vault = self.vault_state();
        // Its key could not be deleted.
        if vault == Vault::Locked && needs_secret(&old) && old.approval == Approval::Approved {
            return Err(vault_locked());
        }
        let previous = match vault {
            Vault::Unlocked => credstore::model_secret_set(&self.cfg.vault, id, None).map_err(|e| format!("The key could not be deleted ({e})."))?,
            _ => None,
        };
        let mut next = g.saved.clone();
        next.providers.retain(|p| p.id != id);
        if vault == Vault::Locked {
            next.keys_to_delete.push(id.into());
        }
        if let Err(e) = self.commit(&mut g, next) {
            if previous.is_some() {
                let _ = credstore::model_secret_undo(&self.cfg.vault, id, credstore::ModelSecretEdit { previous, now: None });
            }
            return Err(e);
        }
        self.end_of(&g, End::Over, id);
        g.held.remove(id);
        g.waiting.remove(id);
        self.audit(action, id, &[], old.proposed_by.as_ref().map(|b| b.audit_session()).unwrap_or_default(), false);
        drop(g);
        if !users.is_empty() {
            self.close_agents(id);
        }
        self.done();
        Ok(())
    }

    /// `background.config.enable`. Switching off needs no vault and ends all access at once.
    pub fn enable(&self, id: &str, on: bool) -> Result<(), String> {
        let mut g = self.lock();
        self.find(&g, id)?;
        let mut next = g.saved.clone();
        for p in next.providers.iter_mut().filter(|p| p.id == id) {
            p.enabled = on;
            p.changed_at = now_ms().max(p.changed_at + 1);
        }
        // Off counts even when the file cannot be written.
        if !on {
            g.held.remove(id);
            g.waiting.remove(id);
            self.end_of(&g, End::SwitchedOff, id);
        }
        self.commit(&mut g, next)?;
        if on {
            self.hold(&mut g, id);
        }
        self.audit("enable", id, &["enabled"], "", false);
        drop(g);
        self.done();
        Ok(())
    }

    pub fn default_tools(&self) -> Option<Vec<String>> {
        self.lock().saved.default_tools.clone()
    }

    pub fn set_default_tools(&self, tools: Vec<String>) -> Result<(), String> {
        let mut g = self.lock();
        let next = Saved { default_tools: Some(super::tools::clean_defaults(tools)), ..g.saved.clone() };
        self.commit(&mut g, next)?;
        drop(g);
        self.done();
        Ok(())
    }

    /// `background.config.setDefault`: "" is the ChatGPT default.
    pub fn set_default(&self, model: &str) -> Result<(), String> {
        let mut g = self.lock();
        let known = model.is_empty()
            || model.split_once('/').is_some_and(|(id, m)| g.saved.providers.iter().any(|p| p.id == id && p.approval == Approval::Approved && p.models.iter().any(|x| x.id == m)));
        if !known {
            return Err(fail("NOT_FOUND", "That model does not exist."));
        }
        let next = Saved { pi_default_model: model.into(), default_lost: false, ..g.saved.clone() };
        self.commit(&mut g, next)?;
        drop(g);
        self.done();
        Ok(())
    }

    /// Takes the copy of this provider's key that "Keep usable" allows, or forgets it.
    fn hold(&self, g: &mut Inner, id: &str) {
        g.held.remove(id);
        if !g.saved.providers.iter().any(|p| p.id == id && p.enabled && p.approval == Approval::Approved) {
            return;
        }
        if let Some(entry) = self.entry(id).filter(|e| e.keep_while_locked) {
            g.held.insert(id.into(), entry);
        }
    }

    /// The Password Store was unlocked.
    pub fn unlocked(&self) {
        let env = (self.cfg.login)();
        let mut g = self.lock();
        self.delete_left_keys(&mut g);
        self.write_waiting(&mut g);
        g.adds = credstore::agents_add(&self.cfg.vault).unwrap_or(g.adds);
        self.handed.refresh(g.adds);
        let ids: Vec<String> = g.saved.providers.iter().map(|p| p.id.clone()).collect();
        for id in ids {
            self.hold(&mut g, &id);
        }
        // Entries from before this was noted.
        let mut next = g.saved.clone();
        let mut noted = false;
        for p in next.providers.iter_mut().filter(|p| !p.key_stored) {
            p.key_stored = self.entry(&p.id).is_some();
            noted |= p.key_stored;
        }
        if noted {
            if let Err(e) = self.commit(&mut g, next) {
                crate::debuglog::log(&format!("[background] provider settings not updated: {e}"));
            }
        }
        self.scan(&mut g, &env);
        drop(g);
        self.done();
    }

    /// Right after a commit that queued deletions: an open vault need not wait for the next unlock.
    fn delete_left_keys_if_unlocked(&self, g: &mut Inner) {
        if self.vault_state() == Vault::Unlocked {
            self.delete_left_keys(g);
        }
    }

    /// The entries of removed providers. An id that has a record again is only taken off the list: an entry is never
    /// deleted while a record names it, and the destination check still guards its key.
    fn delete_left_keys(&self, g: &mut Inner) {
        if g.read_only.is_some() || g.saved.keys_to_delete.is_empty() {
            return;
        }
        let mut next = g.saved.clone();
        next.keys_to_delete.retain(|id| !g.saved.providers.iter().any(|p| &p.id == id) && credstore::model_secret_set(&self.cfg.vault, id, None).is_err());
        if let Err(e) = self.commit(g, next) {
            crate::debuglog::log(&format!("[background] provider settings not updated: {e}"));
        }
    }

    /// The operator pressed Lock: access with a secret ends at once and no key stays in memory. A lock after idle time
    /// calls nothing here.
    pub fn operator_locked(&self) {
        let mut g = self.lock();
        g.held.clear();
        g.waiting.clear();
        g.locks += 1;
        self.handed.forget_copies();
        self.cfg.proxy.end(End::Locked, |t| t.auth != Auth::None || !t.headers.is_empty());
        drop(g);
        self.done();
    }

    /// "End all model access now": every grant, every held key. The caller locks the vault first.
    pub fn end_access(&self) {
        let mut g = self.lock();
        g.held.clear();
        g.waiting.clear();
        g.locks += 1;
        self.handed.forget_copies();
        self.cfg.proxy.end(End::Locked, |_| true);
        drop(g);
        self.done();
    }

    /// How many providers' keys are held for a locked vault.
    pub fn held_keys(&self) -> usize {
        self.lock().held.len()
    }

    fn target(&self, g: &Inner, shell_proxy: ShellProxy, provider: &str, model: &str) -> Result<Target, Refusal> {
        let gone = || Refusal { state: Refused::Missing, text: format!("The model {model} no longer exists. Choose another one.") };
        let p = g.saved.providers.iter().find(|p| p.id == provider).ok_or_else(gone)?;
        if !p.models.iter().any(|m| m.id == model) {
            return Err(gone());
        }
        let refuse = |state| {
            let name = &p.name;
            let text = match state {
                Refused::Locked => LOCKED_MSG.into(),
                Refused::Disabled => format!("{name} is switched off under Agents › Configuration."),
                // An agent chose the name of a waiting provider, so only its id goes into a text an agent gets.
                Refused::Pending => format!("{provider} waits for your approval under Agents › Configuration."),
                Refused::NeedsKey => format!("{name} has no key. Enter it under Agents › Configuration."),
                _ => format!("{name} was changed outside Muya. Review it under Agents › Configuration."),
            };
            Refusal { state, text }
        };
        if p.approval == Approval::Pending {
            return Err(refuse(Refused::Pending));
        }
        if !p.enabled {
            return Err(refuse(Refused::Disabled));
        }
        // Destination and secrets come from the vault, or from what was held of it.
        let (dest, secret) = self.material(g, p).map_err(refuse)?;
        Ok(target_of(p, dest, secret, shell_proxy))
    }

    /// Ends what uses this provider's key, its drafts under test among them.
    fn end_of(&self, g: &Inner, reason: End, id: &str) {
        self.cfg.proxy.end(reason, |t| t.provider == id || g.borrowed.get(&t.provider).is_some_and(|of| of == id));
    }

    /// The grant of a test: of a saved provider, or of a draft under a temporary id. Nothing is saved.
    /// `saving`: it is the check before a save, so a stored key goes wherever that save would take it.
    pub(super) fn trial(&self, req: TestReq, need_models: bool, saving: bool) -> Result<Trial, String> {
        let shell = (self.cfg.shell)();
        let login = (self.cfg.login)();
        let old = req.id.as_deref().map(|id| self.find(&self.lock(), id).cloned()).transpose()?;
        // `as_shown` looked before the name was resolved; the record may be another one by now.
        if saving && old.as_ref().is_some_and(|o| req.shown.as_deref() != Some(rev(o).as_str())) {
            return Err(changed_since());
        }
        let is_draft = req.provider.is_some() || req.key.is_some() || req.key_from.is_some() || !req.headers.is_empty();
        let (temp, run) = (format!("muya-test-{:012x}", rand::rng().random::<u64>() & 0xffff_ffff_ffff), "provider-test");
        if !is_draft {
            let old = old.ok_or_else(|| bad("provider", "is needed: the record to test."))?;
            if old.approval == Approval::Pending {
                return Err(fail("CHANGED", "This provider waits for your approval. Review it first."));
            }
            // Made under the lock, so that a Lock of the operator cannot fall between key and grant.
            let g = self.lock();
            let (dest, secret) = self.material(&g, &old).map_err(|state| match state {
                Refused::Locked => vault_locked(),
                Refused::ChangedOutside => fail("CHANGED", "This provider was changed outside Muya. Review it first."),
                _ => fail("KEY_REQUIRED", "This provider has no key. Review it and enter the key there."),
            })?;
            let grant = self.cfg.proxy.grant(target_of(&old, dest, secret, shell), run)?;
            let saved = Some((old.id.clone(), rev(&old)));
            self.audit("test", &old.id, &[], "", false);
            return Ok(Trial { grant, provider: old, saved, hidden: Vec::new() });
        }
        let mut patch = req.provider.unwrap_or_default();
        if old.is_none() && patch.name.is_none() {
            patch.name = Some("This provider".into());
        }
        let mut new = if need_models { patched(old.as_ref(), &patch)? } else { draft(old.as_ref(), &patch)? };
        let key_from = req.key_from.is_some();
        let approving = req.place.is_some();
        let (key, headers) = typed_secrets(&self.cfg.vault, &new, req.key, req.key_from, req.headers)?;
        let typed = (new.auth == "none" || key.is_some()) && new.header_names.iter().all(|n| headers.contains_key(n));
        // Decided before any name is looked up: a stored key is only ever used for exactly the destination it was saved
        // for, or, right before a save, for what that save lets it go to: the same server, not changed outside Muya.
        let may_go = |e: &ModelSecret, old: &Provider| {
            let unchanged = approving || e.destination == destination(old);
            let has_all = (new.auth == "none" || key.is_some() || e.key.is_some()) && new.header_names.iter().all(|n| headers.contains_key(n) || e.headers.contains_key(n));
            let same_server = origin(&new.base_url).is_some_and(|to| origin(&e.destination.base_url) == Some(to));
            (e.destination == destination(&new) && complete(e)) || (saving && unchanged && has_all && same_server)
        };
        let stored = |g: &Inner| -> Result<Option<ModelSecret>, String> {
            if typed {
                return Ok(None);
            }
            let refused = || fail("KEY_REQUIRED", "Enter the key and the header values to test this.");
            let old = old.as_ref().ok_or_else(refused)?;
            let entry = match self.vault_state() {
                Vault::Unlocked => self.entry(&old.id),
                Vault::Locked => Some(g.held.get(&old.id).cloned().ok_or_else(vault_locked)?),
                Vault::Missing => None,
            };
            let entry = entry.filter(|e| may_go(e, old)).ok_or_else(refused)?;
            Ok(Some(entry))
        };
        stored(&self.lock())?;
        self.check_address(&new)?;
        let mut g = self.lock();
        // The copy of a Password Store entry is not used once the operator has locked it again.
        if key_from && self.vault_state() != Vault::Unlocked {
            return Err(vault_locked());
        }
        if let Some(old) = old.as_ref().filter(|_| saving) {
            if self.find(&g, &old.id).map(rev) != Ok(rev(old)) {
                return Err(changed_since());
            }
        }
        let had = stored(&g)?;
        let borrows = had.is_some();
        let had = had.unwrap_or_default();
        let secret = ModelSecret {
            key: (new.auth != "none").then(|| key.or(had.key)).flatten(),
            headers: new.header_names.iter().filter_map(|n| Some((n.clone(), headers.get(n).cloned().or_else(|| had.headers.get(n).cloned())?))).collect(),
            ..Default::default()
        };
        new.id = temp.clone();
        // What a saved provider would keep from a run, this draft keeps from its test.
        let is_it = |value: &str| value.len() >= MIN_SECRET && secret.key.iter().chain(secret.headers.values()).any(|s| s.as_str() == value);
        let mut hidden: Vec<String> = login.iter().filter(|(_, value)| is_it(value)).map(|(name, _)| name.clone()).collect();
        hidden.extend(new.env_names.iter().filter(|n| !own_env(n)).cloned());
        hidden.retain(|n| !KEPT_ENV.contains(&n.as_str()));
        let grant = self.cfg.proxy.grant(target_of(&new, destination(&new), Some(secret), shell), run)?;
        if let Some(old) = old.as_ref().filter(|_| borrows) {
            g.borrowed.insert(temp.clone(), old.id.clone());
        }
        self.audit("test", old.as_ref().map_or(temp.as_str(), |o| &o.id), &[], "", key_from);
        Ok(Trial { grant, provider: new, saved: None, hidden })
    }

    pub(super) fn trial_over(&self, id: &str) {
        self.lock().borrowed.remove(id);
    }

    /// The outcome of a test of the record as it still is.
    pub(super) fn record_test(&self, id: &str, tested: &str, outcome: Value) {
        let mut g = self.lock();
        let mut next = g.saved.clone();
        let Some(p) = next.providers.iter_mut().find(|p| p.id == id && rev(p) == tested) else { return };
        p.last_test = Some(outcome);
        if self.commit(&mut g, next).is_ok() {
            drop(g);
            self.done();
        }
    }

    /// What a run of `provider`'s `model` would be given, or why it cannot run.
    pub fn resolve(&self, provider: &str, model: &str) -> Result<Target, Refusal> {
        // Asked before the lock: the first time it starts the login shell.
        let shell = (self.cfg.shell)();
        self.target(&self.lock(), shell, provider, model)
    }

    pub fn default_model(&self) -> DefaultModel {
        let g = self.lock();
        match Self::default_state(&g) {
            "lost" => DefaultModel::Lost,
            _ if g.saved.pi_default_model.is_empty() => DefaultModel::ChatGpt,
            _ => DefaultModel::Custom(g.saved.pi_default_model.clone()),
        }
    }

    pub fn claude_user_sign_in(&self) -> bool {
        self.lock().saved.claude_user_sign_in
    }

    /// `background.config.claudeSignIn`.
    pub fn claude_sign_in(&self, on: bool) -> Result<(), String> {
        let mut g = self.lock();
        let mut next = g.saved.clone();
        next.claude_user_sign_in = on;
        self.commit(&mut g, next)?;
        self.audit("claudeSignIn", if on { "on" } else { "off" }, &[], "", false);
        drop(g);
        self.done();
        Ok(())
    }

    /// The `muya-` entries of Pi's `models.json` (§7.6): no port, no secret, no text of anyone in a place Pi evaluates.
    pub fn pi_models(&self) -> Map<String, Value> {
        let g = self.lock();
        let usable = g.saved.providers.iter().filter(|p| p.approval == Approval::Approved && p.enabled);
        usable.map(|p| (p.id.clone(), pi_entry(p))).collect()
    }

    /// The names that no Pi process gets (§7.6): those a provider names, and those whose value is a stored key or header
    /// value. Names found by value are recorded. While the vault is locked only held keys can be compared.
    pub fn hidden_env(&self) -> Vec<String> {
        // Asked before the lock: the first time it starts the login shell.
        let env = (self.cfg.login)();
        let mut g = self.lock();
        self.scan(&mut g, &env)
    }

    fn scan(&self, g: &mut Inner, env: &[(String, String)]) -> Vec<String> {
        let unlocked = self.vault_state() == Vault::Unlocked;
        let mut next = g.saved.clone();
        let mut hidden: Vec<String> = Vec::new();
        for p in &mut next.providers {
            let entry = if unlocked { self.entry(&p.id) } else { g.held.get(&p.id).cloned() };
            let entry = entry.or_else(|| g.waiting.get(&p.id).cloned());
            let secrets: Vec<&Zeroizing<String>> = entry.iter().flat_map(|e| e.key.iter().chain(e.headers.values())).filter(|v| v.len() >= MIN_SECRET).collect();
            for (name, value) in env {
                // A value that is a stored key goes under any name but the kept ones; only other names are recorded.
                let found = secrets.iter().any(|s| s.as_str() == value);
                if found && !p.env_names.contains(name) && env_name(name) && !kept_env(name) && p.env_names.len() < MAX_ENV_NAMES {
                    p.env_names.push(name.clone());
                }
                if found {
                    hidden.push(name.clone());
                }
            }
            hidden.extend(p.env_names.iter().filter(|n| !own_env(n)).cloned());
        }
        if next != g.saved && g.read_only.is_none() {
            let _ = self.commit(g, next);
        }
        hidden.retain(|n| !KEPT_ENV.contains(&n.as_str()));
        hidden.sort();
        hidden.dedup();
        hidden
    }

    /// The grant for one run of `owner`'s agent; empty = the operator started it. Made under the lock, so that a Lock of the
    /// operator cannot fall between key and grant.
    pub fn grant(&self, provider: &str, model: &str, run: &str, owner: &str) -> Result<Grant, Refusal> {
        let shell = (self.cfg.shell)();
        let g = self.lock();
        if g.saved.providers.iter().any(|p| p.id == provider && !p.may_use(owner)) {
            return Err(Refusal { state: Refused::OtherSession, text: OTHER_SESSION.into() });
        }
        let target = self.target(&g, shell, provider, model)?;
        self.cfg.proxy.grant(target, run).map_err(|text| Refusal { state: Refused::Unavailable, text })
    }
}

fn changed_since() -> String {
    fail("CHANGED", "This changed after it was shown. Review it again.")
}

fn in_use(users: &[String]) -> String {
    fail("IN_USE", format_args!("Still used by {}. Close them first.", users.join(", ")))
}

/// Names of what a change touched, for the audit line.
fn changed_fields(old: Option<&Provider>, new: &Provider, key: bool, secrets: bool) -> Vec<&'static str> {
    let Some(old) = old else { return if key { vec!["key"] } else { vec![] } };
    let mut fields = vec![];
    for (name, changed) in [
        ("name", old.name != new.name),
        ("api", old.api != new.api),
        ("baseUrl", old.base_url != new.base_url),
        ("auth", old.auth != new.auth),
        ("headerNames", old.header_names != new.header_names),
        ("network", old.network != new.network),
        ("plainHttp", old.plain_http != new.plain_http),
        ("enabled", old.enabled != new.enabled),
        ("models", old.models != new.models),
        ("compat", old.compat != new.compat),
        ("envNames", old.env_names != new.env_names),
        ("key", key),
        ("vault", secrets && !key),
    ] {
        if changed {
            fields.push(name);
        }
    }
    fields
}

#[cfg(all(test, feature = "test-hooks"))]
#[path = "providers_tests.rs"]
mod tests;
