//! Client MCP discovery and explicit migration between client and gateway ownership.

mod client_json;
pub(super) mod hooks;
pub(super) mod managed;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use serde::{de::IgnoredAny, Deserialize, Serialize};
use serde_json::{json, Value};
use toml_edit::{DocumentMut, Item, Table};
use zeroize::Zeroizing;

use super::{
    config::{Auth, Definition, EnvRef, Sandbox, Transport},
    Failure, Gateway, Result, VaultAccess,
};
use crate::credstore::{self, CredStore};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Client {
    Claude,
    Codex,
    Opencode,
}

impl Client {
    const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::Opencode];

    fn label(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
        }
    }

    fn config(self, home: &Path) -> PathBuf {
        match self {
            Self::Claude => home.join(".claude.json"),
            Self::Codex => std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex"))
                .join("config.toml"),
            Self::Opencode => std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"))
                .join("opencode/opencode.json"),
        }
    }

    fn table(self) -> &'static str {
        match self {
            Self::Claude => "mcpServers",
            Self::Codex => "mcp_servers",
            Self::Opencode => "mcp",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientSource {
    pub client: Client,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

impl ClientSource {
    fn path(&self) -> Result<Vec<&str>> {
        if self.name.is_empty() || self.name.len() > 128 || self.name.chars().any(char::is_control)
        {
            return Err(Failure::bad("Invalid client server name."));
        }
        if let Some(project) = &self.project {
            if self.client != Client::Claude {
                return Err(Failure::bad("Client project scope is unavailable."));
            }
            return Ok(vec!["projects", project, self.client.table(), &self.name]);
        }
        Ok(vec![self.client.table(), &self.name])
    }
}

// This is the complete per-entry listing model. Credential-bearing fields are
// never deserialized by the listing path.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Listed {
    #[serde(rename = "type")]
    transport: Option<String>,
    command: Option<IgnoredAny>,
    url: Option<IgnoredAny>,
    enabled: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Listing {
    #[serde(rename = "mcpServers")]
    claude: BTreeMap<String, Listed>,
    mcp_servers: BTreeMap<String, Listed>,
    mcp: BTreeMap<String, Listed>,
    projects: BTreeMap<String, Project>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Project {
    #[serde(rename = "hasTrustDialogAccepted")]
    trusted: bool,
    #[serde(rename = "mcpServers")]
    claude: BTreeMap<String, Listed>,
}

fn collect(
    output: &mut Vec<Value>,
    client: Client,
    project: Option<&str>,
    items: BTreeMap<String, Listed>,
) {
    for (name, entry) in items {
        let source = ClientSource {
            client,
            name,
            project: project.map(str::to_owned),
        };
        let local = entry.command.is_some() || entry.transport.as_deref() == Some("local");
        let remote = entry.url.is_some()
            || matches!(entry.transport.as_deref(), Some("remote" | "http" | "sse"));
        if source.path().is_err() || (!local && !remote) {
            continue;
        }
        output.push(
            json!({"source":source, "kind":if local {"stdio"} else {"remote"},
            "enabled":entry.enabled, "audited":false}),
        );
    }
}

fn safe_read(path: &Path) -> Result<Option<Zeroizing<String>>> {
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(Failure::unavailable(
                "The client config could not be opened safely.",
            ))
        }
    };
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Err(Failure::unavailable(
            "The client config is not a regular file.",
        ));
    }
    let mut text = Zeroizing::new(String::new());
    (&mut file)
        .take(super::config::LIMIT as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| Failure::bad("The client config is not readable text."))?;
    if text.len() > super::config::LIMIT {
        return Err(Failure::bad("The client config exceeds the size limit."));
    }
    Ok(Some(text))
}

fn bad_config() -> Failure {
    Failure::bad("The client config is invalid. Muya left it unchanged.")
}

pub(super) fn list(home: &Path) -> Value {
    let mut output = Vec::new();
    let mut failures = Vec::new();
    for client in Client::ALL {
        let status = safe_read(&client.config(home)).and_then(|contents| {
            let Some(contents) = contents else {
                return Ok(());
            };
            let config: Listing = match client {
                Client::Codex => toml_edit::de::from_str(&contents).map_err(|_| bad_config())?,
                _ => serde_json::from_str(&contents).map_err(|_| bad_config())?,
            };
            match client {
                Client::Claude => {
                    collect(&mut output, client, None, config.claude);
                    for (project, values) in config.projects {
                        collect(&mut output, client, Some(&project), values.claude);
                    }
                }
                Client::Codex => collect(&mut output, client, None, config.mcp_servers),
                Client::Opencode => collect(&mut output, client, None, config.mcp),
            }
            Ok(())
        });
        if let Err(error) = status {
            failures.push(json!({"client":client, "message":error.message}));
        }
    }
    json!({"clients":output,"warnings":failures})
}

fn parsed_entry(text: &str, source: &ClientSource) -> Result<Option<Value>> {
    let path = source.path()?;
    match source.client {
        Client::Codex => {
            let doc = text.parse::<DocumentMut>().map_err(|_| bad_config())?;
            let Some(node) = doc
                .get(path[0])
                .and_then(Item::as_table_like)
                .and_then(|table| table.get(path[1]))
            else {
                return Ok(None);
            };
            let view = node.as_table_like().ok_or_else(bad_config)?;
            let mut value = serde_json::Map::new();
            for key in ["command", "url", "bearer_token_env_var"] {
                if let Some(s) = view.get(key).and_then(Item::as_str) {
                    value.insert(key.into(), json!(s));
                }
            }
            if let Some(args) = view.get("args").and_then(Item::as_array) {
                let args = args
                    .iter()
                    .map(|arg| arg.as_str().ok_or_else(bad_config))
                    .collect::<Result<Vec<_>>>()?;
                value.insert("args".into(), json!(args));
            }
            if let Some(env) = view.get("env").and_then(Item::as_table_like) {
                let map = env
                    .iter()
                    .map(|(k, v)| Ok((k.into(), json!(v.as_str().ok_or_else(bad_config)?))))
                    .collect::<Result<serde_json::Map<String, Value>>>()?;
                value.insert("env".into(), Value::Object(map));
            }
            if let Some(vars) = view.get("env_vars").and_then(Item::as_array) {
                let vars = vars.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>();
                value.insert("env_vars".into(), json!(vars));
            }
            if let Some(enabled) = view.get("enabled").and_then(Item::as_bool) {
                value.insert("enabled".into(), json!(enabled));
            }
            Ok(Some(Value::Object(value)))
        }
        _ => {
            let doc: Value = serde_json::from_str(text).map_err(|_| bad_config())?;
            Ok(path
                .into_iter()
                .try_fold(&doc, |node, key| node.get(key))
                .cloned())
        }
    }
}

static MIGRATION: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn relay_binary() -> Result<PathBuf> {
    if cfg!(feature = "test-hooks") {
        if let Some(path) = std::env::var_os("MUYA_TEST_GATEWAY_RELAY").map(PathBuf::from) {
            if path.is_absolute() && path.is_file() {
                return Ok(path);
            }
        }
    }
    let executable =
        std::env::current_exe().map_err(|_| Failure::unavailable("Could not locate Muya."))?;
    crate::app_location::stable_mcp_binary(&executable)
        .ok()
        .filter(|path| path.is_file())
        .ok_or_else(|| Failure::unavailable("Muya's client relay is unavailable."))
}

fn write_edit(path: &Path, prior: &str, output: &str) -> Result<()> {
    if safe_read(path)?
        .as_deref()
        .map(String::as_str)
        .unwrap_or("")
        != prior
    {
        return Err(Failure::bad(
            "The client config changed. Open the import dialog again.",
        ));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|_| Failure::unavailable("Could not create the client config folder."))?;
    }
    credstore::atomic_write(path, output.as_bytes())
        .map_err(|_| Failure::unavailable("Could not save the client config safely."))
}

fn remove_entry(text: &str, source: &ClientSource) -> Result<String> {
    if source.client == Client::Codex {
        let mut doc = text.parse::<DocumentMut>().map_err(|_| bad_config())?;
        let table = doc
            .get_mut(source.client.table())
            .and_then(Item::as_table_like_mut)
            .ok_or_else(bad_config)?;
        table.remove(&source.name);
        Ok(doc.to_string())
    } else {
        client_json::edit(text, &source.path()?, None).map_err(Failure::bad)
    }
}

struct Prepared {
    path: PathBuf,
    prior: Zeroizing<String>,
    definition: Definition,
    secret_values: Vec<(String, Zeroizing<String>)>,
    enabled: bool,
    approval: String,
}

fn reference(source: &ClientSource, key: &str) -> String {
    let identity = serde_json::to_vec(source).unwrap_or_default();
    let digest = super::config::digest(&identity);
    format!("mcp-{}-{}-{}", source.client.label(), &digest[..12], key)
}

fn variable(value: &str) -> Option<&str> {
    value
        .strip_prefix("${")
        .and_then(|v| v.strip_suffix('}'))
        .or_else(|| {
            value
                .strip_prefix("{env:")
                .and_then(|v| v.strip_suffix('}'))
        })
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
}

fn credential(value: &str) -> Result<Zeroizing<String>> {
    if let Some(name) = variable(value) {
        return std::env::var(name).map(Zeroizing::new)
            .map_err(|_| Failure::bad("A client environment reference is missing. Set it in the client environment before importing."));
    }
    if value.is_empty() {
        return Err(Failure::bad(
            "An empty environment variable cannot be moved into the vault.",
        ));
    }
    Ok(Zeroizing::new(value.into()))
}

fn prepare(gateway: &Gateway, source: &ClientSource) -> Result<Prepared> {
    let path = source.client.config(&gateway.home);
    let prior = safe_read(&path)?
        .ok_or_else(|| Failure::new("not_found", "The client config was not found."))?;
    let entry = parsed_entry(&prior, source)?
        .ok_or_else(|| Failure::new("not_found", "The client server was not found."))?;
    let enabled = entry["enabled"].as_bool().unwrap_or(true);
    let entry_hash = super::config::digest(&serde_json::to_vec(&entry).map_err(|_| bad_config())?);
    let mut secret_values = Vec::new();
    let mut env_refs = Vec::new();
    let transport = if let Some(url) = entry["url"].as_str() {
        if entry.get("oauth").is_some()
            || entry.get("headersHelper").is_some()
            || entry["type"] == "sse"
        {
            return Err(Failure::bad(
                "OAuth and legacy SSE servers stay with their client.",
            ));
        }
        let (url, query) = super::remote::split_query_credential(url)?;
        let url = url.as_str();
        if query.is_some()
            && (entry["bearer_token_env_var"].is_string()
                || entry["headers"].as_object().is_some_and(|h| !h.is_empty()))
        {
            return Err(Failure::bad(
                "This client server has custom authentication.",
            ));
        }
        let bearer = if query.is_some() {
            None
        } else if let Some(var) = entry["bearer_token_env_var"].as_str() {
            Some(credential(&format!("${{{var}}}"))?)
        } else if let Some(headers) = entry["headers"].as_object() {
            if headers.len() != 1 {
                return Err(Failure::bad(
                    "This client server has custom authentication.",
                ));
            }
            let header = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
                .and_then(|(_, v)| v.as_str())
                .and_then(|v| v.strip_prefix("Bearer "))
                .ok_or_else(|| {
                    Failure::bad("Only explicitly configured bearer authentication can be moved.")
                })?;
            Some(credential(header)?)
        } else {
            None
        };
        if let Some((param, value)) = query {
            let value = credential(&value)?;
            let vault_ref = reference(source, "query");
            secret_values.push((vault_ref.clone(), value));
            Transport::Remote {
                url: url.into(),
                auth: Auth::Query { param, vault_ref },
            }
        } else {
        let Some(bearer) = bearer else {
            return Err(Failure::bad(
                "A remote server without an explicit bearer credential stays with its client.",
            ));
        };
        let vault_ref = reference(source, "bearer");
        secret_values.push((vault_ref.clone(), bearer));
        Transport::Remote {
            url: url.into(),
            auth: Auth::Bearer { vault_ref },
        }
        }
    } else {
        let (command, args) = if source.client == Client::Opencode {
            let mut argv = entry["command"]
                .as_array()
                .ok_or_else(bad_config)?
                .iter()
                .map(|v| v.as_str().map(str::to_owned).ok_or_else(bad_config));
            let command = argv.next().ok_or_else(bad_config)??;
            (command, argv.collect::<Result<_>>()?)
        } else {
            let command = entry["command"].as_str().ok_or_else(bad_config)?.to_owned();
            let args = entry["args"].as_array().map_or(Ok(vec![]), |args| {
                args.iter()
                    .map(|arg| arg.as_str().map(str::to_owned).ok_or_else(bad_config))
                    .collect()
            })?;
            (command, args)
        };
        if Path::new(&command)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| matches!(name, "muya-mcp" | "muya-ssh-mcp"))
        {
            if args.as_slice() == ["--client-server", source.name.as_str()] {
                if let Some(record) =
                    gateway
                        .state
                        .lock()
                        .unwrap()
                        .config
                        .servers
                        .iter()
                        .find(|row| {
                            row.client_relay
                                && row.definition.imported_from.as_ref() == Some(source)
                        })
                {
                    let definition = record.definition.clone();
                    let approval = super::config::digest(
                        format!("{entry_hash}:{}", definition.fingerprint()?).as_bytes(),
                    );
                    return Ok(Prepared {
                        path,
                        prior,
                        definition,
                        secret_values,
                        enabled,
                        approval,
                    });
                }
            }
            return Err(Failure::bad(
                "Muya's built-in MCP connection cannot be moved.",
            ));
        }
        if args.iter().any(|argument| {
            let flag = argument.to_ascii_lowercase();
            let name = flag.split_once('=').map_or(flag.as_str(), |(name, _)| name);
            matches!(
                name,
                "--token"
                    | "--api-key"
                    | "--secret"
                    | "--password"
                    | "--client-secret"
                    | "--header"
                    | "--authorization"
            ) || flag.contains("authorization:")
                || flag.starts_with("bearer ")
                || flag.contains("access_token=")
                || flag.contains("api_key=")
        }) {
            return Err(Failure::bad("Move credentials from command arguments to environment variables before importing."));
        }
        let mut entries = BTreeMap::new();
        let key = if source.client == Client::Opencode {
            "environment"
        } else {
            "env"
        };
        if let Some(vars) = entry[key].as_object() {
            for (key, value) in vars {
                entries.insert(
                    key.clone(),
                    credential(value.as_str().ok_or_else(bad_config)?)?,
                );
            }
        }
        if let Some(vars) = entry["env_vars"].as_array() {
            for name in vars.iter().filter_map(Value::as_str) {
                if !entries.contains_key(name) {
                    entries.insert(name.to_owned(), credential(&format!("${{{name}}}"))?);
                }
            }
        }
        for (name, value) in entries {
            let vault_ref = reference(source, &name);
            secret_values.push((vault_ref.clone(), value));
            env_refs.push(EnvRef { name, vault_ref });
        }
        Transport::Stdio { command, args }
    };
    let definition = Definition {
        name: source.name.clone(),
        transport,
        sandbox: Sandbox::default(),
        env_refs,
        imported_from: Some(source.clone()),
    };
    let mut approval = Zeroizing::new(format!("{entry_hash}:{}", definition.fingerprint()?));
    for (name, value) in &secret_values {
        approval.push_str(&super::config::digest(
            format!("{name}:{}", value.as_str()).as_bytes(),
        ));
    }
    let approval = super::config::digest(approval.as_bytes());
    Ok(Prepared {
        path,
        prior,
        definition,
        secret_values,
        enabled,
        approval,
    })
}

pub(super) fn preview(gateway: &Gateway, source: &ClientSource) -> Result<Value> {
    let selected = prepare(gateway, source)?;
    let mut proof = Gateway::preview(&selected.definition)?;
    proof["definitionHash"] = json!(selected.approval);
    proof["source"] = json!(source);
    Ok(proof)
}

pub(super) fn move_in(
    gateway: &std::sync::Arc<Gateway>,
    source: &ClientSource,
    consent: Option<&str>,
    vault: &CredStore,
) -> Result<()> {
    let _migration = MIGRATION.lock().unwrap();
    let selected = prepare(gateway, source)?;
    if consent != Some(selected.approval.as_str()) {
        return Err(Failure::new(
            "consent_required",
            "Approve this client server before moving it.",
        ));
    }
    let existing = gateway
        .state
        .lock()
        .unwrap()
        .config
        .servers
        .iter()
        .find(|row| row.definition.name == selected.definition.name)
        .cloned();
    if existing
        .as_ref()
        .is_some_and(|row| row.definition.imported_from.as_ref() != Some(source))
    {
        return Err(Failure::bad(
            "A different gateway server already uses this name.",
        ));
    }
    let next = remove_entry(&selected.prior, source)?;
    let mut created = Vec::new();
    let result = (|| {
        for (reference, value) in &selected.secret_values {
            match vault.secret(reference) {
                Ok(existing) if existing.as_str() == value.as_str() => continue,
                Ok(_) => return Err(Failure::bad("An existing import credential has changed.")),
                Err(error) if error.kind == "vault_locked" => return Err(error),
                Err(_) => {}
            }
            let entry = credstore::add_credential(
                vault,
                reference.clone(),
                "MCP client import".into(),
                "api_key".into(),
                value.to_string(),
            )
            .map_err(|_| {
                Failure::unavailable("Could not move the client credential into the vault.")
            })?;
            created.push(entry.id);
        }
        let fingerprint = selected.definition.fingerprint()?;
        gateway.put(selected.definition, Some(&fingerprint))?;
        gateway.set_client_relay(&source.name, false)?;
        if !selected.enabled {
            gateway.enable(&source.name, false)?;
        }
        write_edit(&selected.path, &selected.prior, &next)
    })();
    if result.is_err() {
        if let Some(existing) = existing {
            let mut state = gateway.state.lock().unwrap();
            let mut config = state.config.clone();
            if let Some(record) = config.servers.iter_mut().find(|row| {
                row.definition.name == existing.definition.name
                    && row.definition.imported_from.as_ref() == Some(source)
            }) {
                *record = existing;
                let _ = gateway.persist(&mut state, config);
                Gateway::stop(&mut state, &source.name);
            }
        } else if gateway
            .state
            .lock()
            .unwrap()
            .config
            .servers
            .iter()
            .any(|row| {
                row.definition.name == source.name
                    && row.definition.imported_from.as_ref() == Some(source)
            })
        {
            let _ = gateway.remove(&source.name);
        }
        for id in created {
            let _ = credstore::credstore_cred_remove(id, vault);
        }
    }
    result
}

fn restore_entry(
    text: &str,
    source: &ClientSource,
    definition: &Definition,
    enabled: bool,
    relay: Option<&Path>,
    full_url: Option<&str>,
) -> Result<String> {
    let wrapped = relay.map(|path| Transport::Stdio {
        command: path.to_string_lossy().into_owned(),
        args: vec!["--client-server".into(), definition.name.clone()],
    });
    let transport = wrapped.as_ref().unwrap_or(&definition.transport);
    let names: BTreeSet<_> = if relay.is_none() {
        definition.env_refs.iter().map(|r| &r.name).collect()
    } else {
        BTreeSet::new()
    };
    if source.client == Client::Codex {
        let mut doc = text.parse::<DocumentMut>().map_err(|_| bad_config())?;
        if !doc.contains_key(source.client.table()) {
            doc[source.client.table()] = Item::Table(Table::new());
        }
        let target = doc
            .get_mut(source.client.table())
            .and_then(Item::as_table_like_mut)
            .ok_or_else(bad_config)?;
        let mut entry = Table::new();
        match transport {
            Transport::Stdio { command, args } => {
                entry["command"] = toml_edit::value(command.as_str());
                entry["args"] = toml_edit::value(
                    args.iter()
                        .map(String::as_str)
                        .collect::<toml_edit::Array>(),
                );
                entry["env_vars"] = toml_edit::value(
                    names
                        .iter()
                        .map(|k| k.as_str())
                        .collect::<toml_edit::Array>(),
                );
            }
            Transport::Remote { url, .. } => {
                entry["url"] = toml_edit::value(full_url.unwrap_or(url.as_str()));
                if full_url.is_none() {
                    entry["bearer_token_env_var"] = toml_edit::value("MUYA_MCP_BEARER_TOKEN");
                }
            }
        }
        entry["enabled"] = toml_edit::value(enabled);
        target.insert(&source.name, Item::Table(entry));
        return Ok(doc.to_string());
    }
    let environment = |format: fn(&str) -> String| -> serde_json::Map<String, Value> {
        names
            .iter()
            .map(|k| ((*k).clone(), json!(format(k))))
            .collect()
    };
    let entry = match (transport, source.client) {
        (Transport::Stdio { command, args }, Client::Claude) => {
            json!({"type":"stdio","command":command,"args":args,"env":environment(|n| format!("${{{n}}}"))})
        }
        (Transport::Stdio { command, args }, Client::Opencode) => {
            json!({"type":"local","command":std::iter::once(command).chain(args).collect::<Vec<_>>(),
                "enabled":enabled,"environment":environment(|n| format!("{{env:{n}}}"))})
        }
        (Transport::Remote { .. }, Client::Claude) if full_url.is_some() => {
            json!({"type":"http","url":full_url})
        }
        (Transport::Remote { .. }, Client::Opencode) if full_url.is_some() => {
            json!({"type":"remote","url":full_url,"enabled":enabled})
        }
        (Transport::Remote { url, .. }, Client::Claude) => {
            json!({"type":"http","url":url,"headers":{"Authorization":"Bearer ${MUYA_MCP_BEARER_TOKEN}"}})
        }
        (Transport::Remote { url, .. }, Client::Opencode) => {
            json!({"type":"remote","url":url,"enabled":enabled,"headers":{"Authorization":"Bearer {env:MUYA_MCP_BEARER_TOKEN}"}})
        }
        (_, Client::Codex) => unreachable!("Codex edits its TOML table"),
    };
    client_json::edit(text, &source.path()?, Some(&entry)).map_err(Failure::bad)
}

pub(super) fn move_back(gateway: &Gateway, name: &str, vault: &CredStore) -> Result<()> {
    let _migration = MIGRATION.lock().unwrap();
    let record = gateway
        .state
        .lock()
        .unwrap()
        .config
        .servers
        .iter()
        .find(|entry| entry.definition.name == name)
        .cloned()
        .ok_or_else(|| Failure::new("not_found", "The gateway server was not found."))?;
    let source = record
        .definition
        .imported_from
        .as_ref()
        .ok_or_else(|| Failure::bad("This server was created in Muya."))?;
    if matches!(
        record.definition.transport,
        Transport::Remote {
            auth: Auth::OAuth { .. },
            ..
        }
    ) {
        return Err(Failure::bad("An OAuth credential cannot be moved."));
    }
    let path = source.client.config(&gateway.home);
    let prior = safe_read(&path)?;
    let fallback = if source.client == Client::Codex {
        ""
    } else {
        "{}"
    };
    let text = prior
        .as_ref()
        .map(|contents| contents.as_str())
        .unwrap_or(fallback);
    // A query-parameter credential goes straight back into the client's URL
    // (the client has no way to read the vault), so no relay is involved.
    let restored = match &record.definition.transport {
        Transport::Remote {
            url,
            auth: Auth::Query { param, vault_ref },
        } => {
            let value = vault.secret(vault_ref)?;
            let url = super::remote::remote_endpoint(url)?;
            let full = super::remote::with_query_credential(&url, param, value.as_str());
            Some(Zeroizing::new(String::from(full)))
        }
        _ => None,
    };
    let relay = if restored.is_some() {
        None
    } else if record.definition.has_credentials() {
        Some(relay_binary()?)
    } else {
        None
    };
    if let Some(entry) = parsed_entry(text, source)? {
        let already_restored =
            record.client_relay && entry.to_string().contains("\"--client-server\"");
        if already_restored {
            return Ok(());
        }
        return Err(Failure::bad(
            "A server with this name already exists in the client config.",
        ));
    }
    let output = Zeroizing::new(restore_entry(
        text,
        source,
        &record.definition,
        record.enabled,
        relay.as_deref(),
        restored.as_ref().map(|url| url.as_str()),
    )?);
    let before = prior
        .as_ref()
        .map(|contents| contents.as_str())
        .unwrap_or("");
    if relay.is_some() {
        gateway.set_client_relay(name, true)?;
        if let Err(error) = write_edit(&path, before, &output) {
            let _ = gateway.set_client_relay(name, record.client_relay);
            return Err(error);
        }
    } else {
        write_edit(&path, before, &output)?;
        if let Err(error) = gateway.remove(name) {
            let _ = write_edit(&path, &output, before);
            return Err(error);
        }
        // The credential now lives in the client's URL again; drop the vault copy
        // so a rotated key can be moved in later. A key another server still
        // uses stays.
        let still_used: BTreeSet<String> = gateway
            .state
            .lock()
            .unwrap()
            .config
            .servers
            .iter()
            .flat_map(|row| row.definition.vault_refs().into_iter().map(str::to_owned))
            .collect();
        for reference in record.definition.vault_refs() {
            if !still_used.contains(reference) {
                let _ = credstore::remove_by_label(vault, reference);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod listing_tests {
    use super::Listed;
    use serde::de::{self, Deserialize, Deserializer, Visitor};

    struct ListingFields;

    impl<'de> Deserializer<'de> for ListingFields {
        type Error = de::value::Error;
        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
            Err(de::Error::custom("expected the MCP listing struct"))
        }
        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            _: V,
        ) -> Result<V::Value, Self::Error> {
            assert_eq!(fields, ["type", "command", "url", "enabled"]);
            Err(de::Error::custom("checked listing fields"))
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf option unit
            unit_struct newtype_struct seq tuple tuple_struct map enum identifier ignored_any
        }
    }

    #[test]
    fn listing_struct_has_no_env_or_header_fields() {
        let Err(error) = Listed::deserialize(ListingFields) else {
            panic!("field probe consumed values")
        };
        assert_eq!(error.to_string(), "checked listing fields");
    }
}

#[cfg(test)]
mod query_credential_tests {
    use super::*;

    const SENTINEL: &str = "sentinel-query-key-7f3a91";

    fn setup(entry: Value) -> (tempfile::TempDir, std::sync::Arc<Gateway>, ClientSource) {
        let home = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join(".claude.json"),
            json!({"mcpServers": {"tavily": entry}}).to_string(),
        )
        .unwrap();
        let gateway = Gateway::open(state.path(), home.path()).unwrap();
        std::mem::forget(state);
        let source = ClientSource { client: Client::Claude, name: "tavily".into(), project: None };
        (home, gateway, source)
    }

    #[test]
    fn a_url_credential_moves_to_the_vault_and_never_reaches_config_preview_or_errors() {
        let url = format!("https://mcp.tavily.com/mcp/?tavilyApiKey={SENTINEL}&other=1");
        let (_home, gateway, source) = setup(json!({"type": "http", "url": url}));
        let prepared = prepare(&gateway, &source).unwrap();
        let Transport::Remote { url, auth } = &prepared.definition.transport else { panic!() };
        assert_eq!(url, "https://mcp.tavily.com/mcp/?other=1");
        assert!(matches!(auth, Auth::Query { param, .. } if param == "tavilyApiKey"));
        assert_eq!(prepared.definition.auth_method(), "query");
        assert_eq!(prepared.secret_values.len(), 1);
        assert_eq!(prepared.secret_values[0].1.as_str(), SENTINEL);
        let config = serde_json::to_string(&prepared.definition).unwrap();
        let preview = Gateway::preview(&prepared.definition).unwrap().to_string();
        let shown = preview_via_gateway(&gateway, &source);
        for text in [config, preview, shown, prepared.approval.clone()] {
            assert!(!text.contains(SENTINEL), "{text}");
        }
        // Saving writes the gateway config file; the key must not be in it.
        let fingerprint = prepared.definition.fingerprint().unwrap();
        gateway.put(prepared.definition, Some(&fingerprint)).unwrap();
        let saved = std::fs::read_to_string(gateway.dir.join("gateway-servers.json")).unwrap();
        assert!(!saved.contains(SENTINEL));
        assert!(saved.contains("\"method\":\"query\"") || saved.contains("\"method\": \"query\""));
    }

    fn preview_via_gateway(gateway: &Gateway, source: &ClientSource) -> String {
        preview(gateway, source).unwrap().to_string()
    }

    #[test]
    fn mixed_or_ambiguous_credentials_stay_with_the_client_without_echoing_the_key() {
        for entry in [
            json!({"type":"http","url":format!("https://m.example.com/mcp?key={SENTINEL}"),
                   "headers":{"Authorization":"Bearer other"}}),
            json!({"type":"http","url":format!("https://m.example.com/mcp?key={SENTINEL}&token={SENTINEL}")}),
            json!({"type":"http","url":format!("https://m.example.com/mcp?key={SENTINEL}"),"oauth":{}}),
        ] {
            let (_home, gateway, source) = setup(entry);
            let error = prepare(&gateway, &source).err().expect("must be refused");
            assert!(!format!("{error:?}").contains(SENTINEL));
        }
    }

    #[test]
    fn a_url_without_any_credential_is_still_refused() {
        let (_home, gateway, source) = setup(json!({"type":"http","url":"https://m.example.com/mcp?a=1"}));
        let error = prepare(&gateway, &source).err().unwrap();
        assert!(error.message.contains("without an explicit"));
    }

    #[test]
    fn restore_writes_the_original_url_for_the_client() {
        let (_home, gateway, source) = setup(json!({"type": "http", "url": "https://x.example.com/"}));
        let prepared = prepare(&gateway, &source).err();
        assert!(prepared.is_some());
        let definition: Definition = serde_json::from_value(json!({
            "name": "tavily", "kind": "remote", "url": "https://mcp.tavily.com/mcp/?other=1",
            "auth": {"method": "query", "param": "tavilyApiKey", "vaultRef": "r"}
        })).unwrap();
        let full = format!("https://mcp.tavily.com/mcp/?other=1&tavilyApiKey={SENTINEL}");
        let text = restore_entry("{}", &source, &definition, true, None, Some(&full)).unwrap();
        let entry = &serde_json::from_str::<Value>(&text).unwrap()["mcpServers"]["tavily"];
        assert_eq!(entry["url"], full);
        assert!(entry.get("headers").is_none());
    }

    const ODD_KEY: &str = "a b+/=&~*";

    fn odd_url() -> String {
        let base = super::super::remote::remote_endpoint("https://mcp.tavily.com/mcp/").unwrap();
        super::super::remote::with_query_credential(&base, "tavilyApiKey", ODD_KEY).to_string()
    }

    fn forms(key: &str) -> Vec<String> {
        let form = super::super::remote::with_query_credential(
            &super::super::remote::remote_endpoint("https://x.invalid/").unwrap(),
            "k",
            key,
        );
        let form = form.query().unwrap()[2..].to_owned();
        let pct: String = key
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        vec![key.to_owned(), form, pct]
    }

    fn client_config(home: &Path) -> String {
        std::fs::read_to_string(home.join(".claude.json")).unwrap()
    }

    fn vault_ref_of(gateway: &Gateway, name: &str) -> String {
        let state = gateway.state.lock().unwrap();
        let row = state.config.servers.iter().find(|r| r.definition.name == name).unwrap();
        row.definition.vault_refs()[0].to_owned()
    }

    #[test]
    fn odd_keys_never_appear_raw_form_or_percent_encoded() {
        let (home, gateway, source) = setup(json!({"type": "http", "url": odd_url()}));
        let prepared = prepare(&gateway, &source).unwrap();
        assert_eq!(prepared.secret_values[0].1.as_str(), ODD_KEY);
        let config = serde_json::to_string(&prepared.definition).unwrap();
        let preview = Gateway::preview(&prepared.definition).unwrap().to_string();
        let shown = preview_via_gateway(&gateway, &source);
        let fingerprint = prepared.definition.fingerprint().unwrap();
        gateway.put(prepared.definition, Some(&fingerprint)).unwrap();
        let saved = std::fs::read_to_string(gateway.dir.join("gateway-servers.json")).unwrap();
        assert!(client_config(home.path()).contains("tavilyApiKey"));
        for text in [config, preview, shown, prepared.approval, saved] {
            for form in forms(ODD_KEY) {
                assert!(!text.contains(&form), "{form} in {text}");
            }
        }
    }

    #[test]
    fn move_back_removes_the_vault_copy_so_a_rotated_key_can_move_in_again() {
        let (home, gateway, source) = setup(json!({"type": "http", "url": odd_url()}));
        let store = tempfile::tempdir().unwrap();
        let vault = credstore::test_store(store.path());
        let first = prepare(&gateway, &source).unwrap();
        move_in(&gateway, &source, Some(&first.approval), &vault).unwrap();
        let reference = vault_ref_of(&gateway, "tavily");
        assert_eq!(vault.secret(&reference).unwrap().as_str(), ODD_KEY);
        assert!(!client_config(home.path()).contains("tavilyApiKey"));

        move_back(&gateway, "tavily", &vault).unwrap();
        assert!(vault.secret(&reference).is_err(), "vault entry must be gone");
        assert!(client_config(home.path()).contains("tavilyApiKey"));

        // The key is rotated in the client, then moved in again.
        let rotated = client_config(home.path()).replace("a+b", "z+y");
        std::fs::write(home.path().join(".claude.json"), rotated).unwrap();
        let second = prepare(&gateway, &source).unwrap();
        move_in(&gateway, &source, Some(&second.approval), &vault).unwrap();
        assert!(vault.secret(&reference).unwrap().as_str().starts_with("z y"));
    }

    #[test]
    fn a_vault_ref_shared_by_two_servers_is_kept_until_the_last_one_leaves() {
        let (_home, gateway, source) = setup(json!({"type": "http", "url": odd_url()}));
        let store = tempfile::tempdir().unwrap();
        let vault = credstore::test_store(store.path());
        let prepared = prepare(&gateway, &source).unwrap();
        move_in(&gateway, &source, Some(&prepared.approval), &vault).unwrap();
        let reference = vault_ref_of(&gateway, "tavily");
        let mut twin = gateway
            .state
            .lock()
            .unwrap()
            .config
            .servers
            .iter()
            .find(|r| r.definition.name == "tavily")
            .unwrap()
            .definition
            .clone();
        twin.name = "other".into();
        twin.imported_from =
            Some(ClientSource { client: Client::Claude, name: "other".into(), project: None });
        let fingerprint = twin.fingerprint().unwrap();
        gateway.put(twin, Some(&fingerprint)).unwrap();

        move_back(&gateway, "tavily", &vault).unwrap();
        assert!(vault.secret(&reference).is_ok(), "still used by the other server");
        move_back(&gateway, "other", &vault).unwrap();
        assert!(vault.secret(&reference).is_err(), "last user left");
    }
}
