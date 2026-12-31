//! Consent, catalog and runtime for gateway-managed MCP servers.

mod agent;
mod approval;
mod clients;
mod calls;
mod config;
mod nested;
mod oauth;
mod oauth_protocol;
mod policy;
mod process;
mod rules;
mod standing;
// The model proxy of the background agents shares its address and header rules.
pub(crate) mod remote;
#[cfg(test)]
mod policy_tests;
#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use muya_tool_catalog::{CatalogEntry, Index};
use serde_json::{json, Map, Value};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

pub use agent::{agent_definition, system_addresses};
pub use clients::{Client, ClientSource};
pub use config::{Definition, Transport};
pub use process::Audited;
use config::{Consent, Record, Store};

const OUTPUT_LIMIT: usize = 256 * 1024;
const IDLE: Duration = Duration::from_secs(600);
const CRASH_WINDOW: Duration = Duration::from_secs(300);

pub type Result<T> = std::result::Result<T, Failure>;
type Secret = (String, Zeroizing<String>);
type Emit = dyn Fn(&str, Value) + Send + Sync;

#[derive(Clone, Debug)]
pub struct Failure {
    pub kind: &'static str,
    pub message: String,
    extra: Value,
}

impl Failure {
    pub fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            extra: json!({}),
        }
    }

    fn bad(message: impl Into<String>) -> Self {
        Self::new("invalid_arguments", message)
    }

    fn unavailable(message: impl Into<String>) -> Self {
        Self::new("server_unavailable", message)
    }

    pub fn reply(self) -> Value {
        let mut err = self.extra;
        err["kind"] = json!(self.kind);
        err["message"] = json!(self.message);
        err["hint"] = json!("Check the server in Muya's MCP page.");
        json!({"content": [{"type": "text", "text": self.message}], "isError": true, "structuredContent": {"error": err}})
    }
}

#[derive(Default)]
struct State {
    config: Store,
    running: HashMap<String, Arc<process::Connection>>,
    draining: HashMap<String, Vec<std::sync::Weak<process::Connection>>>,
    starting: HashMap<String, (bool, CancellationToken)>,
    crashes: HashMap<String, VecDeque<Instant>>,
    last_call: HashMap<String, String>,
    oauth: HashMap<String, oauth::Status>,
    next_oauth: u64,
    policies: policy::Policies,
    pending: HashMap<String, approval::Pending>,
    calls: HashMap<String, calls::Call>,
    inner: nested::Cache,
}

pub struct Gateway {
    dir: PathBuf,
    home: PathBuf,
    state: Mutex<State>,
    slots: Arc<Semaphore>,
    startup: Mutex<HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    emit: Arc<Emit>,
    idle: Duration,
    vault: std::sync::OnceLock<std::sync::Weak<crate::credstore::CredStore>>,
    executor: std::sync::OnceLock<tokio::runtime::Handle>,
    oauth_vault: std::sync::OnceLock<Arc<dyn OAuthVault>>,
    approval_ms: std::sync::atomic::AtomicU64,
    reply_ms: std::sync::atomic::AtomicU64,
    prepare: std::sync::OnceLock<Prepare>,
}

/// Runs before a server is started, with its name; it may take longer than a server may take to start.
pub type Prepare = Box<dyn Fn(&str) -> std::result::Result<(), String> + Send + Sync>;

/// For a server without credentials.
struct NoVault;

impl VaultAccess for NoVault {
    fn unlocked(&self) -> bool {
        false
    }
    fn secret(&self, _: &str) -> Result<zeroize::Zeroizing<String>> {
        Err(Failure::new("vault_locked", "This server has no credentials."))
    }
    fn redactions(&self) -> Vec<Secret> {
        vec![]
    }
}

impl Gateway {
    pub fn open(dir: &Path, home: &Path) -> io::Result<Arc<Self>> {
        Self::open_with_events(dir, home, Arc::new(|_, _| {}))
    }

    pub fn open_with_events(dir: &Path, home: &Path, emit: Arc<Emit>) -> io::Result<Arc<Self>> {
        let config = config::load(&dir.join(config::FILE))?;
        let policies = policy::load(&dir.join(policy::FILE));
        let gateway = Arc::new(Self {
            dir: dir.to_path_buf(),
            home: home.to_path_buf(),
            state: Mutex::new(State {
                config,
                policies,
                ..Default::default()
            }),
            slots: Arc::new(Semaphore::new(8)),
            startup: Default::default(),
            emit,
            vault: Default::default(),
            executor: Default::default(),
            prepare: Default::default(),
            oauth_vault: Default::default(),
            reply_ms: std::sync::atomic::AtomicU64::new(calls::REPLY_WAIT.as_millis() as u64),
            approval_ms: std::sync::atomic::AtomicU64::new(
                if cfg!(feature = "test-hooks") {
                    std::env::var("MUYA_TEST_GATEWAY_APPROVAL_MS")
                        .ok()
                        .and_then(|s| s.parse::<u64>().ok())
                        .filter(|n| *n > 0)
                        .unwrap_or(approval::WAIT.as_millis() as u64)
                } else {
                    approval::WAIT.as_millis() as u64
                },
            ),
            idle: if cfg!(feature = "test-hooks") {
                std::env::var("MUYA_TEST_GATEWAY_IDLE_MS")
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok())
                    .filter(|n| *n > 0)
                    .map(Duration::from_millis)
                    .unwrap_or(IDLE)
            } else {
                IDLE
            },
        });
        {
            let state = gateway.state.lock().unwrap();
            gateway.publish(&state.config, &state.policies)?;
        }
        Ok(gateway)
    }

    pub fn attach_vault(&self, vault: &Arc<crate::credstore::CredStore>) {
        let _ = self.vault.set(Arc::downgrade(vault));
    }

    fn store(&self) -> Option<Arc<crate::credstore::CredStore>> {
        self.vault.get().and_then(std::sync::Weak::upgrade)
    }

    fn vault_redactions(&self) -> Vec<Secret> {
        let mut secrets = self
            .vault
            .get()
            .and_then(std::sync::Weak::upgrade)
            .map(|store| store.redactions())
            .unwrap_or_default();
        secrets.extend(self.oauth_redactions());
        secrets
    }

    fn projection(store: &Store, policies: &policy::Policies) -> Option<Value> {
        if store.servers.is_empty() {
            return None;
        }
        let servers: Vec<_> = store
            .servers
            .iter()
            .filter(|r| !r.client_relay)
            .map(|r| &r.definition.name)
            .collect();
        let tools: Vec<_> = store
            .servers
            .iter()
            .filter(|r| r.enabled && !r.pending() && !r.client_relay)
            .flat_map(|r| policy::exposed(r, policies))
            .collect();
        let search_inside = store.servers.iter().any(|r| nested::active(r));
        Some(json!({"servers":servers, "entries":tools, "searchInside":search_inside}))
    }

    fn publish(&self, store: &Store, policies: &policy::Policies) -> io::Result<()> {
        let path = self.home.join(config::VIEW);
        if let Some(view) = Self::projection(store, policies) {
            config::save(&path, &view)?;
        } else if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    fn persist(&self, state: &mut State, next: Store) -> Result<()> {
        let next_bytes = serde_json::to_vec(&next)
            .map_err(|_| Failure::bad("Invalid gateway configuration."))?
            .len();
        let view_bytes = Self::projection(&next, &state.policies)
            .map(|view| view.to_string().len())
            .unwrap_or(0);
        if next_bytes + view_bytes > config::LIMIT {
            return Err(Failure::bad(
                "The gateway configuration and catalog exceed 5 MiB.",
            ));
        }
        config::save(&self.dir.join(config::FILE), &next)
            .map_err(|_| Failure::unavailable("Could not save the gateway configuration."))?;
        state.config = next;
        // The broker always checks the authoritative configuration, including when a
        // read-only filesystem prevents publication of a fresh search snapshot.
        self.publish(&state.config, &state.policies)
            .map_err(|_| Failure::unavailable("Could not publish the tool catalog."))
    }

    pub fn preview(definition: &Definition) -> Result<Value> {
        Ok(
            json!({"definitionHash": definition.fingerprint()?, "definition": definition,
            "network": true, "unsandboxed": definition.unsandboxed()}),
        )
    }

    /// Checks for pasted vault values. True means the check must be repeated before launch.
    fn precheck(&self, definition: &Definition) -> Result<bool> {
        let mut secrets = vec![];
        let mut deferred = false;
        if let Some(store) = self.store() {
            let failed = || Failure::unavailable("Could not check the vault status.");
            let status = crate::credstore::credstore_status(&store).map_err(|_| failed())?;
            match crate::credstore::gateway_values(&store).map_err(|_| failed())? {
                Some(values) => {
                    secrets = values.credentials;
                    secrets.extend(oauth::redactions_from(values.oauth));
                }
                None if status.initialized && definition.has_credentials() => {
                    crate::background::waits::refuse(crate::background::waits::Refused::Locked);
                    return Err(Failure::new(
                        "vault_locked",
                        "The Password Store is locked: unlock it before saving a server definition.",
                    ));
                }
                None => deferred = status.initialized,
            }
        } else {
            secrets = self.oauth_redactions();
        }
        Self::check_definition_values(definition, &secrets)?;
        Ok(deferred)
    }

    fn check_before_launch(&self, record: &Record) -> Result<()> {
        if record.check_vault_before_launch {
            let mut values = self.store().map(|store| crate::credstore::gateway_values(&store)).transpose()
                .map_err(|_| Failure::unavailable("Could not check the server definition against the Password Store."))?
                .flatten().ok_or_else(|| Failure::new("vault_locked", "Unlock the Password Store before starting this server so Muya can check its definition for pasted secrets."))?;
            values.credentials.extend(oauth::redactions_from(values.oauth));
            Self::check_definition_values(&record.definition, &values.credentials)?;
            let mut state = self.state.lock().unwrap();
            let mut next = state.config.clone();
            if let Some(current) = next.servers.iter_mut().find(|r| r.definition.name == record.definition.name
                && r.consent.definition_hash == record.consent.definition_hash && r.check_vault_before_launch) {
                current.check_vault_before_launch = false;
                self.persist(&mut state, next)?;
            }
        }
        Ok(())
    }

    fn check_definition_values(definition: &Definition, secrets: &[Secret]) -> Result<()> {
        let value = serde_json::to_value(definition)
            .map_err(|_| Failure::bad("Invalid server definition."))?;
        let mut checked = value.clone();
        crate::secret_refs::redact_gateway_value(&mut checked, secrets);
        if checked != value {
            return Err(Failure::bad(
                "Use vault references for secrets in server definitions.",
            ));
        }
        Ok(())
    }

    pub fn put(&self, definition: Definition, consent: Option<&str>) -> Result<()> {
        let fingerprint = definition.fingerprint()?;
        if consent != Some(&fingerprint) {
            return Err(Failure::new(
                "consent_required",
                "Approve the current server definition before saving.",
            ));
        }
        let deferred = self.precheck(&definition)?;
        self.save_definition(definition, fingerprint, deferred)
    }

    fn save_definition(&self, definition: Definition, fingerprint: String, check_vault_before_launch: bool) -> Result<()> {
        let name = definition.name.clone();
        let mut state = self.state.lock().unwrap();
        let mut next = state.config.clone();
        let previous = next.servers.iter().find(|r| r.definition.name == name);
        if let Some(source) = definition.imported_from.as_ref() {
            if previous
                .is_some_and(|record| record.definition.imported_from.as_ref() != Some(source))
            {
                return Err(Failure::bad(
                    "A different gateway server already uses this name.",
                ));
            }
        }
        if previous.is_some_and(|r| r.consent.definition_hash == fingerprint) {
            return self.seal_saved(&mut state, &name);
        }
        self.unseal(&name, &state.config)?;
        let enabled = previous.is_none_or(|r| r.enabled);
        let record = Record {
            definition,
            check_vault_before_launch,
            consent: Consent {
                at: chrono::Utc::now().to_rfc3339(),
                definition_hash: fingerprint,
            },
            enabled,
            client_relay: false,
            search_inside: false,
            tools: vec![],
            added_by: None,
            held_off: previous.is_some_and(|r| r.held_off && !r.enabled),
        };
        match next.servers.iter().position(|r| r.definition.name == name) {
            Some(i) => next.servers[i] = record,
            None if next.servers.len() < config::MAX_SERVERS => next.servers.push(record),
            None => return Err(Failure::bad("The gateway server limit is reached.")),
        }
        let result = self.persist(&mut state, next);
        if state
            .config
            .servers
            .iter()
            .any(|r| r.definition.name == name && r.tools.is_empty())
        {
            Self::stop(&mut state, &name);
            state.oauth.remove(&name);
            self.delete_oauth(&name);
            state.crashes.remove(&name);
        }
        result.and_then(|()| self.seal_saved(&mut state, &name))
    }

    /// Set once, by the part of Muya that owns servers which need a preparation.
    pub fn on_prepare(&self, prepare: Prepare) {
        let _ = self.prepare.set(prepare);
    }

    async fn prepared(self: &Arc<Self>, name: &str) -> Result<()> {
        if self.prepare.get().is_none() {
            return Ok(());
        }
        let (me, name) = (self.clone(), name.to_string());
        tokio::task::spawn_blocking(move || me.prepare.get().map_or(Ok(()), |f| f(&name)))
            .await
            .map_err(|_| Failure::unavailable("The server could not be prepared."))?
            .map_err(Failure::unavailable)
    }

    pub fn has(&self, name: &str) -> bool {
        self.state.lock().unwrap().config.servers.iter().any(|r| r.definition.name == name)
    }

    /// A server of Muya itself, whose program is ready to start, and its tools. It holds no credential, so a locked vault does not matter.
    pub async fn put_own(self: &Arc<Self>, definition: Definition) -> Result<()> {
        if definition.has_credentials() {
            return Err(Failure::bad("A server of Muya has no credentials."));
        }
        let (name, hash) = (definition.name.clone(), definition.fingerprint()?);
        self.save_definition(definition, hash, false)?;
        self.discover_ready(&name, &NoVault).await
    }

    pub fn enable(self: &Arc<Self>, name: &str, enabled: bool) -> Result<()> {
        self.enable_by(name, enabled, false)
    }

    pub(super) fn enable_by(self: &Arc<Self>, name: &str, enabled: bool, agent: bool) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.config.clone();
        let record = next
            .servers
            .iter_mut()
            .find(|r| r.definition.name == name)
            .ok_or_else(|| Failure::new("not_found", "Server not found."))?;
        if enabled && record.pending() {
            return Err(Failure::new(
                "pending_approval",
                "Approve or reject this server first: an agent added it.",
            ));
        }
        if agent && enabled && !record.enabled && record.held_off {
            return Err(Failure::new("tool_disabled", "The operator switched this server off. Only the operator can turn it on, on Muya's MCP page."));
        }
        let was = record.clone();
        record.enabled = enabled;
        if enabled {
            record.held_off = false;
        } else if !agent && !record.pending() {
            record.held_off = true;
        }
        if was.held_off != record.held_off {
            // Switching off works with a locked store too; the next unlock saves it there.
            match self.reseal(&was, record) {
                Err(e) if enabled => return Err(e),
                _ => {}
            }
        }
        let result = self.persist(&mut state, next);
        if !enabled
            && state
                .config
                .servers
                .iter()
                .any(|r| r.definition.name == name && !r.enabled)
        {
            Self::stop(&mut state, name);
            state.oauth.remove(name);
        }
        if enabled {
            state.crashes.remove(name);
        }
        drop(state);
        if enabled && result.is_ok() {
            if let Ok(record) = self.record(name) {
                if oauth::is_oauth(&record) {
                    self.oauth_schedule(record, false);
                }
            }
        }
        result
    }

    pub fn remove(&self, name: &str) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        self.remove_in(&mut state, name)
    }

    fn remove_in(&self, state: &mut State, name: &str) -> Result<()> {
        let mut next = state.config.clone();
        next.servers.retain(|r| r.definition.name != name);
        self.unseal(name, &state.config)?;
        let result = self.persist(state, next);
        if !state
            .config
            .servers
            .iter()
            .any(|r| r.definition.name == name)
        {
            Self::stop(state, name);
            state.crashes.remove(name);
            state.last_call.remove(name);
            state.oauth.remove(name);
            self.delete_oauth(name);
            self.drop_policies(state, name);
        }
        result
    }

    fn drain(state: &mut State, name: &str) {
        if let Some(connection) = state.running.remove(name) {
            connection.drain();
            state
                .draining
                .entry(name.into())
                .or_default()
                .push(Arc::downgrade(&connection));
        }
        if let Some((_, cancel)) = state.starting.remove(name) {
            cancel.cancel();
        }
    }

    fn stop(state: &mut State, name: &str) {
        state.inner.remove_server(name);
        if let Some(draining) = state.draining.remove(name) {
            for connection in draining.iter().filter_map(std::sync::Weak::upgrade) {
                connection.cancel.cancel();
            }
        }
        if let Some(connection) = state.running.remove(name) {
            connection.cancel.cancel();
        }
        if let Some((_, cancel)) = state.starting.remove(name) {
            cancel.cancel();
        }
    }

    pub fn vault_locked(&self) {
        let mut state = self.state.lock().unwrap();
        let affected: Vec<_> = state
            .config
            .servers
            .iter()
            .filter(|r| r.definition.has_credentials())
            .map(|r| r.definition.name.clone())
            .collect();
        for name in affected {
            Self::stop(&mut state, &name);
        }
        state.oauth.clear();
    }

    pub fn list(&self) -> Value {
        if let Some(store) = self.store() {
            // Another copy of Muya may have renamed an entry.
            crate::credstore::refresh(&store);
        }
        let state = self.state.lock().unwrap();
        let servers: Vec<_> = state.config.servers.iter().filter(|r| !r.client_relay).map(|record| {
            // For the app: whether "always allow" can be offered, and which rule approved it.
            let target = rules::target(&record.definition);
            let by = record.added_by.as_ref();
            let rule = by.and_then(|by| by.rule.as_ref()).zip(target.as_ref()).map(|(id, (host, _))| json!({"id": id, "host": host}));
            let name = &record.definition.name;
            let oauth = state.oauth.get(name);
            let status = if record.pending() { "pending_approval" }
                else if !record.enabled { "disabled" }
                else if oauth::is_oauth(record) && oauth.is_none_or(oauth::Status::needs_login) { "needs_login" }
                else if state.crashes.get(name).is_some_and(|c| c.len() >= 3) { "error" }
                else if state.running.contains_key(name) { "running" }
                else { "idle" };
            // A waiting server is approved with the hash of all that is shown.
            let mut consent = json!(record.consent);
            let mut wants = Value::Null;
            if record.pending() {
                let (hash, named) = self.shown(record);
                consent["definitionHash"] = json!(hash);
                wants = agent::wants(&record.definition, by.and_then(|a| a.network.as_deref()));
                for secret in wants["secrets"].as_array_mut().into_iter().flatten() {
                    if let Some((_, Some(was))) = secret["name"].as_str().and_then(|name| named.get(name)) {
                        secret["was"] = json!(was);
                    }
                }
            }
            json!({"definition":record.definition, "enabled":record.enabled, "status":status,
                "consent":consent, "toolCount":record.tools.len(), "lastCall":state.last_call.get(name),
                "unsandboxed":record.definition.unsandboxed(),"auth":record.definition.auth_method(),
                "addedBy":record.added_by, "pending":record.pending(),
                "canAllow": record.pending() && target.is_some(), "rule": rule,
                "searchInside":record.search_inside, "nested":nested::pair(&record.tools).is_some(),
                "wants": wants,
                "tokenExpiry": oauth.and_then(oauth::Status::expires_at)})
        }).collect();
        json!({"servers":servers})
    }

    fn set_client_relay(&self, name: &str, relay: bool) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.config.clone();
        let record = next
            .servers
            .iter_mut()
            .find(|record| record.definition.name == name)
            .ok_or_else(|| Failure::new("not_found", "Gateway server not found."))?;
        if record.client_relay == relay {
            return Ok(());
        }
        record.client_relay = relay;
        let result = self.persist(&mut state, next);
        if state
            .config
            .servers
            .iter()
            .any(|record| record.definition.name == name && record.client_relay == relay)
        {
            Self::stop(&mut state, name);
        }
        result
    }

    pub fn client_entries(&self) -> Value {
        let mut entries = clients::list(&self.home);
        let active = clients::hooks::status(&self.home);
        if let Some(rows) = entries["clients"].as_array_mut() {
            for row in rows {
                let client = row["source"]["client"].clone();
                row["audited"] = json!(active["hooks"].as_array().is_some_and(|items| {
                    items.iter().any(|item| {
                        item["client"] == client
                            && item["enabled"] == true
                            && item["disabledByClient"] != true
                    })
                }));
            }
        }
        entries
    }

    pub async fn client_health(&self) -> Value {
        clients::managed::health(&self.home).await
    }

    pub fn client_toggle(&self, source: &ClientSource, enabled: bool) -> Result<Value> {
        clients::managed::toggle(&self.home, source, enabled)?;
        Ok(self.client_entries())
    }

    pub fn client_hooks(&self) -> Value {
        clients::hooks::status(&self.home)
    }

    pub fn client_hook_preview(&self, client: Client, enabled: bool) -> Result<Value> {
        clients::hooks::preview(&self.home, client, enabled)
    }

    pub fn client_hook_configure(
        &self,
        client: Client,
        enabled: bool,
        consent: Option<&str>,
    ) -> Result<Value> {
        clients::hooks::configure(&self.home, client, enabled, consent)
    }

    pub(super) fn record_client_hook(&self, request: &Value, caller: &str) -> bool {
        let client = match request["client"].as_str() {
            Some("claude") => Client::Claude,
            Some("codex") => Client::Codex,
            _ => return false,
        };
        clients::hooks::with_consent(&self.home, client, || super::audit::record_hook(request, caller))
    }

    pub fn repair_client_hooks(&self) {
        clients::hooks::repair(&self.home);
    }

    pub fn client_preview(&self, source: &ClientSource) -> Result<Value> {
        clients::preview(self, source)
    }

    pub fn client_move(
        self: &Arc<Self>,
        source: &ClientSource,
        consent: Option<&str>,
        vault: &crate::credstore::CredStore,
    ) -> Result<()> {
        clients::move_in(self, source, consent, vault)
    }

    pub fn client_restore(
        &self,
        name: &str,
        vault: &crate::credstore::CredStore,
    ) -> Result<()> {
        clients::move_back(self, name, vault)
    }

    pub fn entries(&self) -> Vec<CatalogEntry> {
        self.exposed_entries()
    }

    fn record(&self, name: &str) -> Result<Record> {
        let state = self.state.lock().unwrap();
        let record = state
            .config
            .servers
            .iter()
            .find(|r| r.definition.name == name)
            .ok_or_else(|| Failure::unavailable("The requested server is unavailable."))?;
        // Belt and braces: a pending record is also disabled, but nothing may start for it by any path.
        if record.pending() {
            let waits = "This server waits for the operator's approval, in Muya's request card or on the MCP page.";
            return Err(Failure::new(
                "pending_approval",
                record.added_by.as_ref().and_then(|a| a.reason.as_deref()).unwrap_or(waits),
            ));
        }
        if !record.enabled {
            return Err(Failure::new(
                "server_disabled",
                "The operator disabled this server.",
            ));
        }
        Ok(record.clone())
    }

    pub fn search(&self, query: &str, limit: usize) -> Value {
        let entries = self.entries();
        let hits: Vec<_> = Index::new(&entries)
            .search(&muya_tool_catalog::clip_query(query), limit)
            .into_iter()
            .enumerate()
            .map(|(rank, index)| entries[index].to_json(rank < 3))
            .collect();
        json!({"hits":hits})
    }

    pub fn describe(&self, id: &str) -> Result<Value> {
        let Some(muya_tool_catalog::ToolId::Server(server, requested)) = muya_tool_catalog::parse_id(id) else {
            return Err(Failure::bad("Use a server.tool id."));
        };
        let record = self.record(server)?;
        if record.client_relay {
            return Err(Failure::unavailable("The server is managed by its client."));
        }
        let policies = self.state.lock().unwrap().policies.clone();
        let view = policy::view(&record, &policies);
        let found = view
            .tools
            .iter()
            .find(|t| t.alias.as_deref() == Some(requested))
            .or_else(|| view.tools.iter().find(|t| t.original.name == requested))
            .ok_or_else(|| Failure::new("not_found", "The requested tool is unavailable."))?;
        if !found.enabled {
            return Err(Self::disabled(server, requested));
        }
        let tool = &found.entry();
        let mut info = tool.to_json(true);
        if found.ask {
            info["requiresApproval"] = json!(true);
        }
        info["serverStatus"] = self.list()["servers"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item["definition"]["name"] == server)
            })
            .map(|item| item["status"].clone())
            .unwrap_or(json!("idle"));
        info["auth"] = json!(record.definition.auth_method());
        Ok(
            json!({"content":[{"type":"text","text":format!("{} - {}", tool.id, tool.description)}],
            "isError":false,"structuredContent":{"tool":info}}),
        )
    }

    fn replace_tools(&self, record: &Record, tools: Vec<CatalogEntry>) -> Result<()> {
        let name = &record.definition.name;
        let mut state = self.state.lock().unwrap();
        let mut next = state.config.clone();
        let Some(entry) = next.servers.iter_mut().find(|r| {
            &r.definition.name == name
                && r.enabled
                && r.consent.definition_hash == record.consent.definition_hash
        }) else {
            return Err(Failure::unavailable("The server configuration changed."));
        };
        let mut notices = Vec::new();
        for new in &tools {
            if let Some(old) = entry
                .tools
                .iter()
                .find(|old| old.id == new.id && *old != new)
            {
                let old_hash = config::digest(&serde_json::to_vec(old).unwrap_or_default());
                let new_hash = config::digest(&serde_json::to_vec(new).unwrap_or_default());
                notices.push(
                    json!({"server":name,"tool":new.name,"oldHash":old_hash,"newHash":new_hash}),
                );
            }
        }
        if entry.tools != tools {
            if nested::pair(&entry.tools) != nested::pair(&tools) {
                state.inner.remove_server(name);
            }
            entry.tools = tools;
            self.persist(&mut state, next)?;
        }
        drop(state);
        for notice in notices {
            (self.emit)("muya://gateway-tool-changed", notice.clone());
            tokio::task::spawn_blocking(move || {
                super::audit::record_gateway_event("tool_changed", &notice)
            });
        }
        Ok(())
    }

    fn disabled(server: &str, tool: &str) -> Failure {
        Failure::new(
            "tool_disabled",
            format!("The operator disabled {server}.{tool} in Muya. Do not retry it; ask the operator to turn it on in Muya's MCP page."),
        )
    }

    fn failed(&self, name: &str, fingerprint: &str) {
        let mut state = self.state.lock().unwrap();
        if !state.config.servers.iter().any(|r| {
            r.definition.name == name && r.enabled && r.consent.definition_hash == fingerprint
        }) {
            return;
        }
        let now = Instant::now();
        let history = state.crashes.entry(name.to_owned()).or_default();
        history.retain(|at| now.duration_since(*at) < CRASH_WINDOW);
        history.push_back(now);
        let error = history.len() == 3;
        drop(state);
        if error {
            (self.emit)("muya://gateway-server-error", json!({"server":name}));
        }
    }
}

fn bounded_result(mut result: Value, secrets: &[Secret]) -> Result<Value> {
    let bytes =
        serde_json::to_vec(&result).map_err(|_| Failure::unavailable("Invalid tool output."))?;
    if bytes.len() > OUTPUT_LIMIT {
        let mut error = Failure::new("output_truncated", "The tool response exceeded 256 KiB.");
        error.extra = json!({"size":bytes.len(), "handle":config::digest(&bytes)});
        return Err(error);
    }
    crate::secret_refs::redact_gateway_value(&mut result, secrets);
    if serde_json::to_vec(&result).map_or(true, |bytes| bytes.len() > OUTPUT_LIMIT) {
        return Err(Failure::new(
            "output_truncated",
            "The redacted tool response exceeded 256 KiB.",
        ));
    }
    if result.get("isError").is_none() {
        result["isError"] = json!(false);
    }
    Ok(result)
}

fn arguments_for(tool: &CatalogEntry, arguments: &Value) -> Result<Map<String, Value>> {
    let valid = arguments.as_object().filter(|_| {
        jsonschema::validator_for(&tool.input_schema)
            .is_ok_and(|validator| validator.is_valid(arguments))
    });
    valid.cloned().ok_or_else(|| {
        let mut error = Failure::bad("The arguments do not match the tool schema.");
        error.extra["schema"] = tool.input_schema.clone();
        error
    })
}

/// Access the shared vault by reference. The broker and the app route both use
/// the same locked store.
pub trait VaultAccess: Sync {
    fn unlocked(&self) -> bool;
    fn secret(&self, reference: &str) -> Result<Zeroizing<String>>;
    fn redactions(&self) -> Vec<Secret>;
}

impl VaultAccess for crate::credstore::CredStore {
    fn unlocked(&self) -> bool {
        crate::credstore::is_unlocked(self)
    }

    fn secret(&self, reference: &str) -> Result<Zeroizing<String>> {
        if !self.unlocked() {
            return Err(Failure::new("vault_locked", "The Password Store is locked: the user has to unlock it in Muya."));
        }
        crate::credstore::secret_for_ref(self, reference).map_err(|_| {
            Failure::new(
                "auth_required",
                "A configured vault reference could not be resolved.",
            )
        })
    }

    fn redactions(&self) -> Vec<Secret> {
        crate::credstore::list_meta(self)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|m| self.secret(&m.label).ok().map(|value| (m.label, value)))
            .collect()
    }
}

/// Private credential storage supplied by the broker host, outside the agent
/// credential namespace. Only OAuth lifecycle code uses these operations.
pub trait OAuthVault: VaultAccess + Send {
    fn oauth_get(&self, name: &str) -> std::result::Result<Option<Zeroizing<String>>, String>;
    fn oauth_set(
        &self,
        name: &str,
        value: Option<Zeroizing<String>>,
    ) -> std::result::Result<(), String>;
    /// Takes over what another copy of Muya has saved; best effort.
    fn oauth_refresh(&self);
    /// Writes only while there is an entry, and with `seen` only while it is that one; `false` when nothing was written.
    fn oauth_replace(
        &self,
        name: &str,
        seen: Option<&str>,
        value: Option<Zeroizing<String>>,
    ) -> std::result::Result<bool, String>;
    fn oauth_entries(&self) -> Vec<(String, Zeroizing<String>)>;
}

impl OAuthVault for crate::credstore::CredStore {
    fn oauth_get(&self, name: &str) -> std::result::Result<Option<Zeroizing<String>>, String> {
        crate::credstore::gateway_oauth_get(self, name)
    }
    fn oauth_set(
        &self,
        name: &str,
        value: Option<Zeroizing<String>>,
    ) -> std::result::Result<(), String> {
        crate::credstore::gateway_oauth_set(self, name, value)
    }
    fn oauth_refresh(&self) {
        crate::credstore::refresh(self);
    }
    fn oauth_replace(
        &self,
        name: &str,
        seen: Option<&str>,
        value: Option<Zeroizing<String>>,
    ) -> std::result::Result<bool, String> {
        crate::credstore::gateway_oauth_replace(self, name, seen, value)
    }
    fn oauth_entries(&self) -> Vec<(String, Zeroizing<String>)> {
        crate::credstore::gateway_oauth_entries(self)
    }
}

pub(super) struct BrokerVault<'a, H>(pub &'a H);

impl<H: crate::broker::BrokerHost> VaultAccess for BrokerVault<'_, H> {
    fn unlocked(&self) -> bool {
        self.0.vault_is_unlocked()
    }

    fn secret(&self, reference: &str) -> Result<Zeroizing<String>> {
        if !self.unlocked() {
            return Err(Failure::new("vault_locked", "The Password Store is locked: the user has to unlock it in Muya."));
        }
        self.0.vault_secret_for_ref(reference).map_err(|_| {
            Failure::new(
                "auth_required",
                "A configured vault reference could not be resolved.",
            )
        })
    }

    fn redactions(&self) -> Vec<Secret> {
        self.0
            .vault_list_meta()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|m| self.secret(&m.label).ok().map(|value| (m.label, value)))
            .collect()
    }
}
