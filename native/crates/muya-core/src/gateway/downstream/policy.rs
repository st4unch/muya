//! Per-server tool policies: an alias, a model-facing description, an enable switch, "ask every time" and
//! argument defaults for each discovered tool.
//!
//! The policies live in their own file (`gateway-tool-policies.json`), keyed by server name and bound to the
//! server's *identity* (transport kind plus command and arguments, or URL). A server that was replaced under
//! the same name has another identity, so its policies are stale: reported, never applied. Nothing here is
//! stored inside a gateway `Record`: `put` rebuilds records with empty tools.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::{fs, io};

use muya_tool_catalog::CatalogEntry;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::config::{self, Record, Transport};
use super::{Failure, Gateway, Result, VaultAccess};

pub const FILE: &str = "gateway-tool-policies.json";
/// A vault placeholder an agent may write in an argument; a default must never carry one.
pub const SECRET_MARK: &str = "{{muya-secret:";
const LIMIT: usize = 1024 * 1024;
const MAX_DESCRIPTION: usize = 4096;
const MAX_DEFAULTS_BYTES: usize = 16 * 1024;
const SENSITIVE: [&str; 10] = [
    "password",
    "secret",
    "token",
    "apikey",
    "api_key",
    "key",
    "auth",
    "credential",
    "cookie",
    "passphrase",
];

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Policies {
    pub version: u32,
    #[serde(default)]
    pub servers: BTreeMap<String, ServerPolicy>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inner: BTreeMap<String, BTreeMap<String, Mode>>,
}

impl Default for Policies {
    fn default() -> Self {
        Self {
            version: 1,
            servers: BTreeMap::new(),
            inner: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode { On, Ask, Off }

pub(super) fn inner<'a>(record: &Record, policies: &'a Policies) -> Option<&'a BTreeMap<String, Mode>> {
    let name = &record.definition.name;
    (policies.servers.get(name)?.identity == identity(&record.definition)).then(|| policies.inner.get(name)).flatten()
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct ServerPolicy {
    pub identity: String,
    #[serde(default)]
    pub tools: BTreeMap<String, ToolPolicy>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ToolPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub ask: bool,
    #[serde(default)]
    pub defaults: Map<String, Value>,
}

impl Default for ToolPolicy {
    fn default() -> Self {
        Self {
            alias: None,
            description: None,
            enabled: true,
            ask: false,
            defaults: Map::new(),
        }
    }
}

/// Load the policy file. A missing file is empty. A file that cannot be read (too large, not JSON, wrong
/// version) is treated as empty and a copy is kept next to it as `.bad`: the file itself is not touched, and
/// the next save by the operator replaces it.
pub fn load(path: &Path) -> Policies {
    let bytes = match fs::File::open(path) {
        Ok(file) => {
            let mut bytes = Vec::new();
            match file.take((LIMIT + 1) as u64).read_to_end(&mut bytes) {
                Ok(_) => bytes,
                Err(error) => {
                    eprintln!("muya: gateway tool policies unreadable ({error}); none applied");
                    return Policies::default();
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Policies::default(),
        Err(error) => {
            eprintln!("muya: gateway tool policies unreadable ({error}); none applied");
            return Policies::default();
        }
    };
    let parsed: std::result::Result<Policies, String> = if bytes.len() > LIMIT {
        Err("too large".into())
    } else {
        serde_json::from_slice::<Policies>(&bytes)
            .map_err(|e| e.to_string())
            .and_then(|p| {
                if p.version == 1 {
                    Ok(p)
                } else {
                    Err("unknown version".into())
                }
            })
    };
    match parsed {
        Ok(policies) => policies,
        Err(why) => {
            let mut bad = path.as_os_str().to_owned();
            bad.push(".bad");
            let kept = fs::copy(path, &bad).is_ok();
            eprintln!(
                "muya: gateway tool policies invalid ({why}); none applied{}",
                if kept {
                    ", a copy was kept as .bad"
                } else {
                    ""
                }
            );
            Policies::default()
        }
    }
}

pub fn save(path: &Path, policies: &Policies) -> io::Result<()> {
    let size = serde_json::to_vec(policies)?.len();
    if size > LIMIT {
        return Err(io::Error::other(
            "gateway tool policies exceed their size limit",
        ));
    }
    config::save(path, policies)
}

/// What a server is, for the purpose of its policies: the transport kind plus command and arguments, or the
/// URL. Environment references, sandbox paths and credentials are not part of it, so changing a key reference
/// keeps the policies while pointing the name at another program drops them.
pub fn identity(definition: &config::Definition) -> String {
    let mut data = Vec::new();
    match &definition.transport {
        Transport::Stdio { command, args } => {
            data.extend_from_slice(b"stdio\0");
            data.extend_from_slice(command.as_bytes());
            for arg in args {
                data.push(0);
                data.extend_from_slice(arg.as_bytes());
            }
        }
        Transport::Remote { url, .. } => {
            data.extend_from_slice(b"remote\0");
            data.extend_from_slice(url.as_bytes());
        }
    }
    config::digest(&data)
}

pub fn sensitive_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    SENSITIVE.iter().any(|word| lower.contains(word))
}

fn bad(message: impl Into<String>) -> Failure {
    Failure::new("bad", message)
}

fn check_alias_syntax(alias: &str) -> Result<()> {
    let ok = (1..=64).contains(&alias.len())
        && alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(bad(
            "An alias uses 1 to 64 letters, digits, underscores or hyphens.",
        ))
    }
}

fn check_description(text: &str) -> Result<()> {
    if text.chars().count() > MAX_DESCRIPTION {
        return Err(bad(format!(
            "The description is longer than {MAX_DESCRIPTION} characters."
        )));
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(bad("The description contains control characters."));
    }
    Ok(())
}

/// Every default must name a property of the tool's schema, must not be a credential, and must satisfy that
/// property's own schema. The message names the first problem.
pub fn check_defaults(
    tool: &CatalogEntry,
    defaults: &Map<String, Value>,
) -> std::result::Result<(), String> {
    if defaults.is_empty() {
        return Ok(());
    }
    if Value::Object(defaults.clone()).to_string().len() > MAX_DEFAULTS_BYTES {
        return Err("The defaults are too large.".into());
    }
    let properties = tool
        .input_schema
        .get("properties")
        .and_then(Value::as_object);
    for (key, value) in defaults {
        let Some(schema) = properties.and_then(|p| p.get(key)) else {
            return Err(format!("\"{key}\" is not a parameter of {}.", tool.name));
        };
        if sensitive_name(key) || schema["writeOnly"] == true || schema["format"] == "password" {
            return Err(format!(
                "\"{key}\" looks like a credential: Muya never stores a default for it."
            ));
        }
        if value.to_string().contains(SECRET_MARK) {
            return Err(format!("The default for \"{key}\" contains a vault secret placeholder, which is never stored."));
        }
        let mut wrapper = Map::new();
        wrapper.insert("type".into(), json!("object"));
        wrapper.insert("properties".into(), json!({ key: schema }));
        for shared in ["$defs", "definitions"] {
            if let Some(defs) = tool.input_schema.get(shared) {
                wrapper.insert(shared.into(), defs.clone());
            }
        }
        let validator = jsonschema::validator_for(&Value::Object(wrapper)).map_err(|_| {
            format!("The schema of \"{key}\" cannot be checked, so no default can be set for it.")
        })?;
        let probe = json!({ key: value });
        let problem = validator.iter_errors(&probe).next().map(|error| error.to_string());
        if let Some(error) = problem {
            return Err(format!("The default for \"{key}\" does not match the tool schema: {error}"));
        }
    }
    Ok(())
}

/// One policy as the operator saves it: validated against the discovered tool and the policies of the other
/// tools of the same server. An alias equal to the tool's own name is no alias; empty text is no override.
pub fn validate(
    record: &Record,
    tool: &str,
    mut policy: ToolPolicy,
    others: &BTreeMap<String, ToolPolicy>,
) -> Result<ToolPolicy> {
    let Some(entry) = record.tools.iter().find(|t| t.name == tool) else {
        return Err(bad(format!("{tool} is not a tool this server offers.")));
    };
    policy.alias = policy
        .alias
        .map(|a| a.trim().to_owned())
        .filter(|a| !a.is_empty());
    if let Some(alias) = policy.alias.clone() {
        if alias == tool {
            policy.alias = None;
        } else {
            check_alias_syntax(&alias)?;
            if record.tools.iter().any(|t| t.name == alias) {
                return Err(bad(format!(
                    "The alias \"{alias}\" is already the name of a tool of this server."
                )));
            }
            if others
                .iter()
                .any(|(name, other)| name != tool && other.alias.as_deref() == Some(alias.as_str()))
            {
                return Err(bad(format!(
                    "The alias \"{alias}\" is already used by another tool of this server."
                )));
            }
        }
    }
    policy.description = policy.description.filter(|d| !d.trim().is_empty());
    if let Some(description) = &policy.description {
        check_description(description)?;
    }
    check_defaults(entry, &policy.defaults).map_err(bad)?;
    Ok(policy)
}

/// A request body (`{alias, description, enabled, ask, defaults}`) as a policy; shape errors only.
pub fn parse(request: &Value) -> Result<ToolPolicy> {
    let text = |key: &str| -> Result<Option<String>> {
        match &request[key] {
            Value::Null => Ok(None),
            Value::String(s) => Ok(Some(s.clone())),
            _ => Err(bad(format!("{key} must be text or null."))),
        }
    };
    let flag = |key: &str, default: bool| -> Result<bool> {
        match &request[key] {
            Value::Null => Ok(default),
            Value::Bool(b) => Ok(*b),
            _ => Err(bad(format!("{key} must be true or false."))),
        }
    };
    let defaults = match &request["defaults"] {
        Value::Null => Map::new(),
        Value::Object(map) => map.clone(),
        _ => return Err(bad("defaults must be an object.")),
    };
    Ok(ToolPolicy {
        alias: text("alias")?,
        description: text("description")?,
        enabled: flag("enabled", true)?,
        ask: flag("ask", false)?,
        defaults,
    })
}

/// One tool after the policies of its server were applied.
pub struct Tool {
    pub original: CatalogEntry,
    /// The policy as stored (default values when the server's policies are stale).
    pub configured: ToolPolicy,
    /// The alias in force; `None` when absent or when it no longer fits.
    pub alias: Option<String>,
    pub description: Option<String>,
    pub enabled: bool,
    pub ask: bool,
    /// The defaults in force; empty when they no longer fit the schema.
    pub defaults: Map<String, Value>,
    pub problems: Vec<String>,
}

impl Tool {
    pub fn exposed_name(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.original.name)
    }

    /// The entry an agent sees: alias for the name, the operator's description when there is one.
    pub fn entry(&self) -> CatalogEntry {
        let mut entry = self.original.clone();
        if let Some(alias) = &self.alias {
            entry.id = format!("{}.{alias}", entry.server);
            entry.name = alias.clone();
        }
        if let Some(description) = &self.description {
            entry.description = description.clone();
        }
        entry
    }
}

pub struct View {
    pub stale: bool,
    pub tools: Vec<Tool>,
    /// Policies for tools the server no longer offers (only once it was discovered).
    pub orphaned: Vec<String>,
}

/// The effective tools of one server. A policy whose identity differs from the current definition is stale and
/// ignored as a whole. Aliases and defaults are re-checked against what the server offers now.
pub fn view(record: &Record, policies: &Policies) -> View {
    let current = identity(&record.definition);
    let server = policies.servers.get(&record.definition.name);
    let stale = server.is_some_and(|s| s.identity != current);
    let active = server.filter(|_| !stale);
    let originals: BTreeSet<&str> = record.tools.iter().map(|t| t.name.as_str()).collect();
    let mut claimed: BTreeSet<String> = BTreeSet::new();
    let mut tools = Vec::with_capacity(record.tools.len());
    for original in &record.tools {
        let configured = active
            .and_then(|s| s.tools.get(&original.name))
            .cloned()
            .unwrap_or_default();
        let mut problems = Vec::new();
        let mut alias = None;
        if let Some(wanted) = configured.alias.as_deref().filter(|a| *a != original.name) {
            if check_alias_syntax(wanted).is_err() {
                problems.push(format!("The alias \"{wanted}\" is not a valid alias."));
            } else if originals.contains(wanted) {
                problems.push(format!(
                    "The alias \"{wanted}\" is now the name of a tool of this server."
                ));
            } else if !claimed.insert(wanted.to_owned()) {
                problems.push(format!(
                    "The alias \"{wanted}\" is used by another tool of this server."
                ));
            } else {
                alias = Some(wanted.to_owned());
            }
        }
        let description = match configured.description.as_deref() {
            Some(text) if check_description(text).is_ok() => Some(text.to_owned()),
            Some(_) => {
                problems.push("The description override is not valid.".into());
                None
            }
            None => None,
        };
        let defaults = match check_defaults(original, &configured.defaults) {
            Ok(()) => configured.defaults.clone(),
            Err(message) => {
                problems.push(message);
                Map::new()
            }
        };
        tools.push(Tool {
            original: original.clone(),
            enabled: configured.enabled,
            ask: configured.ask,
            alias,
            description,
            defaults,
            problems,
            configured,
        });
    }
    let orphaned = match active {
        Some(s) if !record.tools.is_empty() => s
            .tools
            .keys()
            .filter(|k| !originals.contains(k.as_str()))
            .cloned()
            .collect(),
        _ => vec![],
    };
    View {
        stale,
        tools,
        orphaned,
    }
}

/// The entries an agent may see for this server: disabled tools are gone, aliases and descriptions applied.
pub fn exposed(record: &Record, policies: &Policies) -> Vec<CatalogEntry> {
    if !policies.servers.contains_key(&record.definition.name) {
        return record.tools.clone();
    }
    view(record, policies)
        .tools
        .iter()
        .filter(|t| t.enabled)
        .map(Tool::entry)
        .collect()
}

/// What `run` needs about the requested tool.
pub struct Plan {
    pub tool: CatalogEntry,
    pub alias: Option<String>,
    pub enabled: bool,
    pub ask: bool,
    pub defaults: Map<String, Value>,
}

/// Resolve the name an agent used (an alias, or the original name) to the discovered tool and its policy.
/// `None` when the server offers no such tool.
pub fn plan(record: &Record, policies: &Policies, requested: &str) -> Option<Plan> {
    let view = view(record, policies);
    let tool = view
        .tools
        .iter()
        .find(|t| t.alias.as_deref() == Some(requested))
        .or_else(|| view.tools.iter().find(|t| t.original.name == requested))?;
    Some(Plan {
        tool: tool.original.clone(),
        alias: tool.alias.clone(),
        enabled: tool.enabled,
        ask: tool.ask,
        defaults: tool.defaults.clone(),
    })
}

/// The arguments with the defaults filled in. Only absent keys are filled: an explicit `false`, `0` or `""`
/// wins. Anything that is not an object is returned as it is (the schema check refuses it).
pub fn merge_defaults(arguments: &Value, defaults: &Map<String, Value>) -> Value {
    let Some(given) = arguments.as_object() else {
        return arguments.clone();
    };
    let mut merged = given.clone();
    for (key, value) in defaults {
        merged.entry(key.clone()).or_insert_with(|| value.clone());
    }
    Value::Object(merged)
}

fn tool_json(tool: &Tool) -> Value {
    let original = &tool.original;
    json!({
        "name": original.name,
        "description": original.description,
        "inputSchema": original.input_schema,
        "readOnly": original.read_only,
        "destructive": original.destructive,
        "alias": tool.configured.alias,
        "effectiveName": tool.exposed_name(),
        "effectiveDescription": tool.description.as_deref().unwrap_or(&original.description),
        "descriptionOverride": tool.configured.description,
        "enabled": tool.configured.enabled,
        "ask": tool.configured.ask,
        "defaults": tool.configured.defaults,
        "state": if tool.problems.is_empty() { "ok" } else { "invalid" },
        "problems": tool.problems,
    })
}

impl Gateway {
    fn publish_policies(&self, state: &mut super::State, next: Policies) -> Result<()> {
        save(&self.dir.join(FILE), &next)
            .map_err(|_| Failure::unavailable("Could not save the tool policies."))?;
        state.policies = next;
        self.publish(&state.config, &state.policies)
            .map_err(|_| Failure::unavailable("Could not publish the tool catalog."))
    }

    fn policy_changed(&self, server: &str, tool: Option<&str>) {
        (self.emit)(
            "muya://gateway-tool-changed",
            json!({"server": server, "tool": tool, "policy": true}),
        );
    }

    /// Every discovered tool of one server with its stored policy and what it comes to.
    pub fn tool_policies(&self, name: &str) -> Result<Value> {
        let state = self.state.lock().unwrap();
        let record = state
            .config
            .servers
            .iter()
            .find(|r| r.definition.name == name)
            .ok_or_else(|| Failure::new("not_found", "Server not found."))?;
        let view = view(record, &state.policies);
        Ok(json!({
            "server": name,
            "identity": identity(&record.definition),
            "stale": view.stale,
            "relay": record.client_relay,
            "discovered": !record.tools.is_empty(),
            "tools": view.tools.iter().map(tool_json).collect::<Vec<_>>(),
            "orphaned": view.orphaned,
            "inner": inner(record, &state.policies).into_iter().flatten().map(|(id, mode)| json!({"id":id,"mode":mode})).collect::<Vec<_>>(),
        }))
    }

    /// Store the operator's policy for one tool. A policy of this server stored under another identity is
    /// dropped first: saving never carries an old server's settings over to the one now under that name.
    pub fn tool_policy_save(&self, name: &str, tool: &str, request: &Value) -> Result<Value> {
        let parsed = parse(request)?;
        let mut state = self.state.lock().unwrap();
        let record = state
            .config
            .servers
            .iter()
            .find(|r| r.definition.name == name)
            .cloned()
            .ok_or_else(|| Failure::new("not_found", "Server not found."))?;
        let current = identity(&record.definition);
        let mut next = state.policies.clone();
        let entry = next.servers.entry(name.to_owned()).or_default();
        if entry.identity != current {
            next.inner.remove(name);
            *entry = ServerPolicy {
                identity: current,
                tools: BTreeMap::new(),
            };
        }
        let others = entry.tools.clone();
        let policy = validate(&record, tool, parsed, &others)?;
        if policy == ToolPolicy::default() {
            entry.tools.remove(tool);
        } else {
            entry.tools.insert(tool.to_owned(), policy);
        }
        if entry.tools.is_empty() && !next.inner.contains_key(name) {
            next.servers.remove(name);
        }
        self.publish_policies(&mut state, next)?;
        let result = view(&record, &state.policies)
            .tools
            .iter()
            .find(|t| t.original.name == tool)
            .map(tool_json)
            .unwrap_or(Value::Null);
        drop(state);
        self.policy_changed(name, Some(tool));
        Ok(result)
    }

    pub fn inner_policy_save(&self, name: &str, id: &str, mode: &Value) -> Result<()> {
        if !muya_tool_catalog::valid_inner_id(id) {
            return Err(bad("Use a valid inner tool id."));
        }
        let mode: Option<Mode> = serde_json::from_value(mode.clone()).map_err(|_| bad("Mode must be on, ask, off or null."))?;
        let id = id.to_ascii_lowercase();
        let mut state = self.state.lock().unwrap();
        let record = state.config.servers.iter().find(|r| r.definition.name == name)
            .ok_or_else(|| Failure::new("not_found", "Server not found."))?;
        let mut next = state.policies.clone();
        if let Some(mode) = mode {
            let current = identity(&record.definition);
            let server = next.servers.entry(name.to_owned()).or_default();
            if current != server.identity {
                *server = ServerPolicy { identity: current, ..Default::default() };
                next.inner.remove(name);
            }
            next.inner.entry(name.to_owned()).or_default().insert(id, mode);
        } else if let Some(rules) = next.inner.get_mut(name) {
            rules.remove(&id);
            if rules.is_empty() {
                next.inner.remove(name);
                if next.servers.get(name).is_some_and(|s| s.tools.is_empty()) {
                    next.servers.remove(name);
                }
            }
        }
        self.publish_policies(&mut state, next)?;
        drop(state);
        self.policy_changed(name, None);
        Ok(())
    }

    /// Remove the policy of one tool and nothing else.
    pub fn tool_policy_reset(&self, name: &str, tool: &str) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if !state
            .config
            .servers
            .iter()
            .any(|r| r.definition.name == name)
        {
            return Err(Failure::new("not_found", "Server not found."));
        }
        let mut next = state.policies.clone();
        let Some(entry) = next.servers.get_mut(name) else {
            return Ok(());
        };
        if entry.tools.remove(tool).is_none() {
            return Ok(());
        }
        if entry.tools.is_empty() && !next.inner.contains_key(name) {
            next.servers.remove(name);
        }
        self.publish_policies(&mut state, next)?;
        drop(state);
        self.policy_changed(name, Some(tool));
        Ok(())
    }

    /// A removed server takes its policies with it.
    pub(super) fn drop_policies(&self, state: &mut super::State, name: &str) {
        if state.policies.servers.contains_key(name) {
            let mut next = state.policies.clone();
            next.servers.remove(name);
            next.inner.remove(name);
            let _ = save(&self.dir.join(FILE), &next).map(|()| state.policies = next);
        }
    }

    /// The effective tools of every enabled, approved server that this gateway runs itself.
    pub(super) fn exposed_entries(&self) -> Vec<CatalogEntry> {
        let state = self.state.lock().unwrap();
        state
            .config
            .servers
            .iter()
            .filter(|r| r.enabled && !r.pending() && !r.client_relay)
            .flat_map(|r| exposed(r, &state.policies))
            .collect()
    }

    /// Run one tool for the operator's "Test Tool": the same enforcement as an agent's call (a disabled tool is
    /// refused, defaults merge, "ask" still waits for the operator), attributed to the app and audited with
    /// `via: "test"`. The audit holds types and lengths only; the arguments and the result are not stored.
    pub async fn tool_test(
        self: &Arc<Self>,
        name: &str,
        tool: &str,
        arguments: &Value,
        access: &(impl VaultAccess + ?Sized),
    ) -> Result<Value> {
        let relay = self
            .state
            .lock()
            .unwrap()
            .config
            .servers
            .iter()
            .find(|r| r.definition.name == name)
            .map(|r| r.client_relay)
            .ok_or_else(|| Failure::new("not_found", "Server not found."))?;
        let id = format!("{name}.{tool}");
        let started = std::time::Instant::now();
        let audited = self.run_audited(&id, arguments, access, relay, super::calls::APP).await;
        let elapsed = started.elapsed().as_millis() as u64;
        let summary: Map<String, Value> = arguments
            .as_object()
            .into_iter()
            .flatten()
            .map(|(key, value)| {
                let kind = match value {
                    Value::String(_) => "string",
                    Value::Number(_) => "number",
                    Value::Bool(_) => "boolean",
                    Value::Array(_) => "array",
                    Value::Object(_) => "object",
                    Value::Null => "null",
                };
                let len = match value {
                    Value::String(s) => Some(s.chars().count()),
                    Value::Array(a) => Some(a.len()),
                    Value::Object(o) => Some(o.len()),
                    _ => None,
                };
                (key.clone(), json!({"type": kind, "len": len}))
            })
            .collect();
        let outcome = match &audited.result {
            Ok(value) if value["isError"] == true => "tool_error",
            Ok(_) => "ok",
            Err(failure) => failure.kind,
        };
        let mut record = json!({
            "id": id, "via": "test", "client": "unknown", "outcome": outcome, "durationMs": elapsed,
            "argsSummary": summary, "canonicalTool": audited.canonical, "decision": audited.decision,
        });
        if let Ok(value) = &audited.result {
            record["resultBytes"] = json!(serde_json::to_vec(value).map_or(0, |bytes| bytes.len()));
        }
        super::super::audit::record_now(&record, "muya-app", None);
        audited.result.map(|result| json!({"result": result, "durationMs": elapsed}))
    }
}
