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
        let bearer = if let Some(var) = entry["bearer_token_env_var"].as_str() {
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
                entry["url"] = toml_edit::value(url.as_str());
                entry["bearer_token_env_var"] = toml_edit::value("MUYA_MCP_BEARER_TOKEN");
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

pub(super) fn move_back(gateway: &Gateway, name: &str) -> Result<()> {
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
    let relay = if record.definition.has_credentials() {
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
    let output = restore_entry(
        text,
        source,
        &record.definition,
        record.enabled,
        relay.as_deref(),
    )?;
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
