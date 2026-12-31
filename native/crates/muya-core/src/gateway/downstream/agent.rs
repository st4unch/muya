//! Servers an agent adds to the gateway (`mcp_add_server`, `mcp_list_servers`, `mcp_remove_server`;
//! docs/prd-agent-add-mcp.md). The agent names a vault secret and how to send it; it never holds a value. The
//! stored record is the operator's own kind (same validation, same sandbox, same persist) plus an `addedBy` mark.

use std::collections::BTreeMap;

use super::{
    config::{AddedBy, Auth, Consent, Definition, EnvRef, Record, Sandbox, Transport},
    remote, Failure, Gateway, Result, VaultAccess,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

/// Servers one installation may hold that agents added (the operator's own are not counted).
pub const MAX_AGENT_SERVERS: usize = 16;

const KEYS: [&str; 8] = ["name", "url", "program", "args", "env", "secret", "sendAs", "sandboxPaths"];

/// `bearer`, `header:<Name>` or `query:<param>`.
fn parse_auth(send_as: &str, secret: &str) -> Result<Auth> {
    let vault_ref = secret.to_string();
    let how = send_as.trim();
    if how == "bearer" {
        return Ok(Auth::Bearer { vault_ref });
    }
    if let Some(name) = how.strip_prefix("header:") {
        let name = name.trim();
        if name.is_empty() {
            return Err(Failure::bad(
                "sendAs \"header:<Name>\" needs a header name.",
            ));
        }
        return Ok(Auth::Headers {
            headers: vec![EnvRef {
                name: name.into(),
                vault_ref,
            }],
        });
    }
    if let Some(param) = how.strip_prefix("query:") {
        let param = param.trim();
        if !remote::credential_param(param) {
            return Err(Failure::bad(format!(
                "sendAs \"query:<param>\" supports these parameters: {}.",
                remote::QUERY_CREDENTIALS.join(", ")
            )));
        }
        return Ok(Auth::Query {
            param: param.into(),
            vault_ref,
        });
    }
    Err(Failure::bad(
        "sendAs must be \"bearer\", \"header:<Name>\" or \"query:<param>\".",
    ))
}

fn text<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.as_str())),
        _ => Err(Failure::bad(format!("`{key}` must be a non-empty string."))),
    }
}

/// The definition an agent's arguments describe. `secret_exists` answers whether the vault holds a secret of that
/// name; the reply to an unknown name carries no name and no value.
pub fn agent_definition(
    args: &Value,
    secret_exists: &dyn Fn(&str) -> Result<bool>,
) -> Result<Definition> {
    let Some(map) = args.as_object() else {
        return Err(Failure::bad("Arguments must be an object."));
    };
    if let Some(unknown) = map.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(Failure::bad(format!(
            "`{}` is not an argument of mcp_add_server.",
            unknown.chars().take(40).collect::<String>()
        )));
    }
    let name = text(args, "name")?
        .ok_or_else(|| Failure::bad("`name` is required."))?
        .trim()
        .to_string();
    let (url, command) = (text(args, "url")?, text(args, "program")?);
    let secret = text(args, "secret")?;
    let send_as = text(args, "sendAs")?;
    let check = |what: &str, secret: &str| -> Result<()> {
        if secret_exists(secret)? {
            return Ok(());
        }
        Err(Failure::bad(format!(
            "The Password Store has no entry with that name ({what}). See list_secrets. If the operator has not stored it yet, \
             ask them to add it in Muya's Password Store, or store it with add_secret, which asks the operator."
        )))
    };
    let paths = match args.get("sandboxPaths") {
        None => vec![],
        Some(value) => serde_json::from_value::<Vec<PathBuf>>(value.clone())
            .map_err(|_| Failure::bad("`sandboxPaths` must be an array of absolute folder paths."))?,
    };
    let (transport, env_refs) = match (url, command) {
        (Some(_), Some(_)) | (None, None) => {
            return Err(Failure::bad(
                "Give either `url` (remote) or `program` (local).",
            ))
        }
        (Some(url), None) => {
            if map.contains_key("args") || map.contains_key("env") || map.contains_key("sandboxPaths") {
                return Err(Failure::bad(
                    "`args`, `env` and `sandboxPaths` apply to a local `program` server.",
                ));
            }
            let auth = match (secret, send_as) {
                (None, None) => Auth::None,
                (Some(secret), Some(how)) => {
                    check("secret", secret)?;
                    parse_auth(how, secret)?
                }
                _ => return Err(Failure::bad("`secret` and `sendAs` go together.")),
            };
            (
                Transport::Remote {
                    url: url.trim().to_string(),
                    auth,
                },
                vec![],
            )
        }
        (None, Some(command)) => {
            if secret.is_some() || send_as.is_some() {
                return Err(Failure::bad("A local server gets credentials as environment variables: use `env` {VAR: secret name}."));
            }
            let args_list = match args.get("args") {
                None | Some(Value::Null) => vec![],
                Some(Value::Array(items)) => items
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| Failure::bad("`args` must be an array of strings."))
                    })
                    .collect::<Result<Vec<_>>>()?,
                _ => return Err(Failure::bad("`args` must be an array of strings.")),
            };
            let env: BTreeMap<String, String> = match args.get("env") {
                None | Some(Value::Null) => BTreeMap::new(),
                Some(Value::Object(m)) => m
                    .iter()
                    .map(|(k, v)| {
                        v.as_str()
                            .map(|s| (k.clone(), s.to_string()))
                            .ok_or_else(|| Failure::bad("`env` values are vault secret names."))
                    })
                    .collect::<Result<_>>()?,
                _ => {
                    return Err(Failure::bad(
                        "`env` must be an object of {VAR: vault secret name}.",
                    ))
                }
            };
            let mut refs = Vec::new();
            for (var, secret) in env {
                check(
                    &format!("env {}", var.chars().take(64).collect::<String>()),
                    &secret,
                )?;
                refs.push(EnvRef {
                    name: var,
                    vault_ref: secret,
                });
            }
            (
                Transport::Stdio {
                    command: command.trim().to_string(),
                    args: args_list,
                },
                refs,
            )
        }
    };
    // An agent can propose read paths, but cannot turn off the sandbox.
    let definition = Definition {
        name,
        transport,
        env_refs,
        sandbox: Sandbox { enabled: true, paths },
        imported_from: None,
    };
    definition.fingerprint()?;
    Ok(definition)
}

/// A name safe to put in the audit whatever the agent sent.
fn audit_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .take(48)
        .collect()
}

/// Who approves: the operator with a click, the operator with "always allow", or a rule after an agent's add or change.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum By {
    Click,
    Allow,
    Agent,
}

impl Gateway {
    pub(super) fn audit_dir(&self) -> std::path::PathBuf {
        self.home.join(".claude").join("muya-audit")
    }

    /// Writes one audit line for an `mcp_*` tool call (also a refused one) on the caller's behalf.
    pub fn audit_agent(&self, tool: &str, server: &str, session: &str, outcome: &str, auth: &str) {
        self.audit_agent_fields(tool, server, session, outcome, auth, &[]);
    }

    /// [`audit_agent`](Self::audit_agent) plus the NAMES of the fields an update changed.
    pub fn audit_agent_fields(&self, tool: &str, server: &str, session: &str, outcome: &str, auth: &str, fields: &[&str]) {
        super::super::audit::record_agent_server(
            &self.audit_dir(),
            tool,
            &audit_name(server),
            session,
            outcome,
            auth,
            fields,
        );
    }

    /// Adds `definition` for `session` as a PENDING server: stored, disabled, never connected. Nothing is spawned,
    /// no credential is resolved and no tool is offered until the operator approves it.
    pub async fn agent_add_server(self: &Arc<Self>, definition: Definition, session: &str) -> Result<Value> {
        let name = definition.name.clone();
        let auth = definition.auth_method();
        let added = async {
            let network = check_agent_host(&definition).await?;
            self.agent_put_in(definition, session, network)
        }
        .await;
        if let Err(error) = added {
            self.audit_agent("mcp_add_server", &name, session, error.kind, auth);
            return Err(error);
        }
        self.audit_agent("mcp_add_server", &name, session, "ok", auth);
        let approved = self.judge(&name, session).await;
        (self.emit)(
            "muya://gateway-agent-added",
            json!({"server": name, "session": session, "approvalNeeded": !approved}),
        );
        Ok(self.agent_view(&name).unwrap_or_else(|| json!({"name": name})))
    }

    #[cfg(test)]
    pub(super) fn agent_put(&self, definition: Definition, session: &str) -> Result<()> {
        self.agent_put_in(definition, session, None)
    }

    pub(super) fn agent_put_in(&self, mut definition: Definition, session: &str, network: Option<&'static str>) -> Result<()> {
        definition.fingerprint()?;
        if ["muya", "muya-mcp", "muya-ssh-mcp"].iter().any(|r| definition.name.eq_ignore_ascii_case(r)) {
            return Err(Failure::bad("This name is reserved."));
        }
        definition.sandbox.paths = super::process::agent_read_paths(&self.home, &definition.sandbox.paths)?;
        let check_vault_before_launch = self.precheck(&definition)?;
        self.check_script_access(&definition)?;
        let fingerprint = definition.fingerprint()?;
        let mut state = self.state.lock().unwrap();
        // Tool ids are `<name>.<tool>` and are compared as written: two names that differ only in case would
        // read as one server to an agent, so the name is unique whatever its case.
        if state
            .config
            .servers
            .iter()
            .any(|r| r.definition.name.eq_ignore_ascii_case(&definition.name))
        {
            return Err(Failure::new(
                "name_taken",
                "A gateway server with this name already exists (names ignore case). Choose another name.",
            ));
        }
        if state.config.servers.iter().filter(|r| r.added_by.is_some()).count() >= MAX_AGENT_SERVERS {
            return Err(Failure::bad("The limit of agent-added servers is reached. Remove one first."));
        }
        if state.config.servers.len() >= super::config::MAX_SERVERS {
            return Err(Failure::bad("The gateway server limit is reached."));
        }
        let at = chrono::Utc::now().to_rfc3339();
        let name = definition.name.clone();
        let mut next = state.config.clone();
        next.servers.push(Record {
            definition,
            check_vault_before_launch,
            consent: Consent { at: at.clone(), definition_hash: fingerprint },
            enabled: false,
            client_relay: false,
            search_inside: false,
            tools: vec![],
            added_by: Some(AddedBy { session: session.to_string(), at, approved_at: None, network: network.map(str::to_string), rule: None, bound_entries: vec![], reason: None}),
            held_off: false,
        });
        self.persist(&mut state, next)?;
        Ok(())
    }

    /// The operator approves what the row showed (`consent_hash` is that definition's hash): the server turns on
    /// and its tools are found. Anything the agent changed since makes the hash differ and nothing is approved.
    /// A remote host is resolved again now (`addresses`) and must still be public: a name that pointed somewhere
    /// harmless when the agent added it may point inside the network by the time of approval.
    pub fn approve(&self, name: &str, consent_hash: Option<&str>, addresses: &dyn Fn(&str, u16) -> Vec<std::net::IpAddr>) -> Result<()> {
        self.approve_by(name, consent_hash, addresses, By::Click)?;
        let auth = self.state.lock().unwrap().config.servers.iter().find(|r| r.definition.name == name).map(|r| r.definition.auth_method());
        self.audit_agent("operator_approve_server", name, "", "ok", auth.unwrap_or_default());
        Ok(())
    }

    /// One save that approves and enables, by a click or (`by_rule`) by a standing rule, which is read again in this
    /// step. Answers the id of the rule.
    pub(super) fn approve_by(&self, name: &str, consent_hash: Option<&str>, addresses: &dyn Fn(&str, u16) -> Vec<std::net::IpAddr>, how: By) -> Result<Option<String>> {
        let by_rule = how != By::Click;
        let shown = self.state.lock().unwrap().config.servers.iter().find(|r| r.definition.name == name && r.pending()).cloned();
        if let Some(record) = shown {
            self.still_there(&record, consent_hash, addresses)?;
        }
        let mut state = self.state.lock().unwrap();
        let mut next = state.config.clone();
        let record = next
            .servers
            .iter_mut()
            .find(|r| r.definition.name == name)
            .ok_or_else(|| Failure::new("not_found", "Server not found."))?;
        if !record.pending() {
            return Err(Failure::new("not_pending", "This server is not waiting for approval."));
        }
        if how == By::Agent && record.held_off {
            return Err(Failure::new("tool_disabled", "The operator switched this server off."));
        }
        let index = next.servers.iter().position(|r| r.definition.name == name).expect("found above");
        next.servers[index].held_off = false;
        let store = self.store();
        let locked = store.as_ref().is_some_and(|s| !crate::credstore::is_unlocked(s));
        // Without the store nothing says which entries the names lead to, and so which value would be sent.
        if locked && next.servers[index].definition.has_credentials() {
            return Err(Failure::new("vault_locked", "Unlock the Password Store to approve this server: it is sent an entry of it."));
        }
        if consent_hash != Some(self.shown_hash(&next.servers[index]).as_str()) {
            return Err(Failure::new("consent_required", super::standing::CHANGED_SINCE));
        }
        let rule = match store.filter(|_| !locked) {
            Some(store) => self.seal(&store, &mut next, index, by_rule, consent_hash)?,
            None if by_rule => return Err(Failure::new("no_rule", "No rule covers this server.")),
            None => None,
        };
        let record = &mut next.servers[index];
        record.enabled = true;
        if let Some(by) = record.added_by.as_mut() {
            (by.approved_at, by.reason) = (Some(chrono::Utc::now().to_rfc3339()), None);
            by.rule = rule.clone();
        }
        state.crashes.remove(name);
        self.persist(&mut state, next)?;
        Ok(rule)
    }

    pub(super) fn still_there(&self, record: &Record, consent_hash: Option<&str>, addresses: &dyn Fn(&str, u16) -> Vec<std::net::IpAddr>) -> Result<()> {
        match &record.definition.transport {
            Transport::Remote { url, .. } => self.same_place(&record.definition.name, consent_hash, host_verdict(url, addresses)?),
            _ => Ok(()),
        }
    }

    /// The card said where the host is. If it leads somewhere else by now, the new place is stored for the next
    /// look and this approval does not count.
    fn same_place(&self, name: &str, consent_hash: Option<&str>, now: &str) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.config.clone();
        let Some(record) = next.servers.iter_mut().find(|r| r.definition.name == name && r.pending() && consent_hash == Some(self.shown_hash(r).as_str())) else {
            return Ok(()); // the approval itself says what is wrong
        };
        let Some(by) = record.added_by.as_mut() else { return Ok(()) };
        if by.network.as_deref().is_none_or(|shown| shown == now) {
            return Ok(());
        }
        by.network = Some(now.to_string());
        self.persist(&mut state, next)?;
        Err(Failure::new("consent_required", &format!("The host now leads to another place: {now}. Look at the request again.")))
    }

    /// Who asked for a pending server, and when (Unix milliseconds).
    pub fn asked_by(&self, name: &str) -> Option<(String, u64)> {
        self.asker(name, true)
    }

    /// The same for one that a rule has just approved.
    pub fn asked_by_approved(&self, name: &str) -> Option<(String, u64)> {
        self.asker(name, false)
    }

    fn asker(&self, name: &str, pending: bool) -> Option<(String, u64)> {
        let state = self.state.lock().unwrap();
        let record = state.config.servers.iter().find(|r| r.definition.name == name && r.pending() == pending)?;
        let by = record.added_by.as_ref()?;
        let at = chrono::DateTime::parse_from_rfc3339(&record.consent.at).ok()?.timestamp_millis();
        Some((by.session.clone(), at.max(0) as u64))
    }

    /// The operator rejects a pending server: it is deleted.
    pub fn reject(&self, name: &str) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        match state.config.servers.iter().find(|r| r.definition.name == name) {
            None => return Err(Failure::new("not_found", "Server not found.")),
            Some(r) if !r.pending() => return Err(Failure::new("not_pending", "This server is not waiting for approval.")),
            Some(_) => {}
        }
        self.remove_in(&mut state, name)?;
        drop(state);
        self.audit_agent("operator_reject_server", name, "", "ok", "");
        Ok(())
    }

    /// Removes a server only when an agent added it (the mark is checked under the same lock as the removal).
    pub fn agent_remove_server(&self, name: &str, session: &str) -> Result<()> {
        let result = {
            let mut state = self.state.lock().unwrap();
            match state.config.servers.iter().find(|r| r.definition.name == name) {
                None => Err(Failure::new("not_found", "No gateway server has this name.")),
                Some(record) if record.added_by.is_none() => Err(Failure::new(
                    "not_agent_added",
                    "The operator added this server. Only the operator can remove it, on Muya's MCP page.",
                )),
                Some(record) if record.held_off => Err(Failure::new("tool_disabled", "The operator switched this server off. Only the operator can remove it, on Muya's MCP page.")),
                Some(_) => self.remove_in(&mut state, name),
            }
        };
        let auth = "";
        match &result {
            Ok(()) => {
                self.audit_agent("mcp_remove_server", name, session, "ok", auth);
                (self.emit)(
                    "muya://gateway-agent-removed",
                    json!({"server": name, "session": session}),
                );
            }
            Err(error) => self.audit_agent("mcp_remove_server", name, session, error.kind, auth),
        }
        result
    }

    fn agent_view(&self, name: &str) -> Option<Value> {
        self.agent_list()["servers"]
            .as_array()?
            .iter()
            .find(|s| s["name"] == name)
            .cloned()
    }

    /// What an agent may see of the gateway's servers. For one an agent added: its address or program (the agent
    /// supplied it), state and tool ids. For the operator's: the name only.
    pub fn agent_list(&self) -> Value {
        let listed = self.list();
        let state = self.state.lock().unwrap();
        let servers: Vec<Value> = listed["servers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let name = entry["definition"]["name"].as_str()?;
                let record = state.config.servers.iter().find(|r| r.definition.name == name)?;
                if record.added_by.is_none() {
                    return Some(json!({"name": name, "addedByAgent": false}));
                }
                let mut view = json!({
                    "name": name,
                    "kind": if matches!(record.definition.transport, Transport::Remote { .. }) { "remote" } else { "local" },
                    "enabled": entry["enabled"], "status": entry["status"], "toolCount": entry["toolCount"],
                    "auth": entry["auth"], "addedByAgent": true, "pendingApproval": record.pending(),
                });
                if record.check_vault_before_launch {
                    // Do not give agents unchecked URLs, commands or paths: they might contain pasted values.
                    view["needsPasswordStoreCheck"] = json!(true);
                    return Some(view);
                }
                match &record.definition.transport {
                    Transport::Remote { url, .. } => view["url"] = json!(url),
                    Transport::Stdio { command, args } => {
                        view["program"] = json!(command);
                        view["args"] = json!(args);
                        if !record.definition.sandbox.paths.is_empty() {
                            view["sandboxPaths"] = json!(record.definition.sandbox.paths);
                        }
                    }
                }
                view["tools"] = json!(record.tools.iter().map(|t| t.id.clone()).collect::<Vec<_>>());
                Some(view)
            })
            .collect();
        json!({"servers": servers})
    }

    /// Edits a server an agent added (docs/prd-agent-add-mcp.md, "Update rules"). The patch is merged into the
    /// stored definition and validated like an add. A changed definition is a new server for trust: new consent,
    /// no cached tools, no running connection, tools discovered again; if that fails the old record is put back.
    pub async fn agent_update_server(
        self: &Arc<Self>,
        name: &str,
        patch: &Value,
        session: &str,
        access: &(impl VaultAccess + ?Sized),
        secret_exists: &(dyn Fn(&str) -> Result<bool> + Sync),
    ) -> Result<Value> {
        let tool = "mcp_update_server";
        let old = {
            let state = self.state.lock().unwrap();
            let record = state.config.servers.iter().find(|r| r.definition.name == name);
            match record {
                None => Err(Failure::new("not_found", "No gateway server has this name.")),
                Some(r) if r.added_by.is_none() => Err(Failure::new(
                    "not_agent_added",
                    "The operator added this server. Only the operator can edit it, on Muya's MCP page.",
                )),
                Some(r) => Ok(r.clone()),
            }
        };
        let old = match old {
            Ok(old) => old,
            Err(error) => {
                self.audit_agent(tool, name, session, error.kind, "");
                return Err(error);
            }
        };
        let auth = old.definition.auth_method();
        let plan = plan_update(&old, patch, secret_exists);
        let (mut definition, enabled, fields) = match plan {
            Ok(plan) => plan,
            Err(error) => {
                self.audit_agent(tool, name, session, error.kind, auth);
                return Err(error);
            }
        };
        let names: Vec<&str> = fields.iter().map(String::as_str).collect();
        if fields.is_empty() {
            return self.agent_view(name).ok_or_else(|| Failure::new("not_found", "No gateway server has this name."));
        }
        let changed_definition = fields.iter().any(|f| f != "enabled");
        let result: Result<()> = async {
            if old.pending() && patch.get("enabled") == Some(&json!(true)) {
                return Err(Failure::new(
                    "pending_approval",
                    "This server waits for the operator's approval, in Muya's request card or on the MCP page. Only the operator can turn it on.",
                ));
            }
            if changed_definition {
                let network = if fields.iter().any(|f| f == "url") { Some(check_agent_host(&definition).await?) } else { None };
                definition.sandbox.paths = super::process::agent_read_paths(&self.home, &definition.sandbox.paths)?;
                let check_vault_before_launch = self.precheck(&definition)?;
                if fields.iter().any(|f| matches!(f.as_str(), "program" | "args" | "sandboxPaths")) {
                    self.check_script_access(&definition)?;
                }
                let fingerprint = definition.fingerprint()?;
                let mut state = self.state.lock().unwrap();
                let mut next = state.config.clone();
                let record = next.servers.iter_mut().find(|r| r.definition.name == name && r.consent.definition_hash == old.consent.definition_hash);
                let Some(record) = record else { return Err(Failure::unavailable("The server changed while it was being updated. Try again.")) };
                // A changed definition is a new server for trust: off, unapproved, no cached tools, nothing running.
                // The definition that was approved must never keep running with the new fields.
                record.definition = definition.clone();
                record.check_vault_before_launch = check_vault_before_launch;
                record.consent = Consent { at: chrono::Utc::now().to_rfc3339(), definition_hash: fingerprint };
                record.tools = vec![];
                record.search_inside = false;
                record.enabled = false;
                if let Some(by) = record.added_by.as_mut() {
                    by.withdraw();
                    // Who asks now is who changed it, also when another session added it.
                    by.session = session.to_string();
                    if let Some(network) = network {
                        by.network = network.map(str::to_string);
                    }
                }
                self.unseal(name, &state.config)?;
                self.persist(&mut state, next)?;
                Self::stop(&mut state, name);
                state.oauth.remove(name);
                self.delete_oauth(name);
                state.crashes.remove(name);
            } else {
                self.enable_by(name, enabled, true)?;
                if enabled && self.record(name).is_ok_and(|r| r.tools.is_empty()) {
                    self.discover(name, access).await?;
                }
            }
            Ok(())
        }
        .await;
        match result {
            Ok(()) => {
                self.audit_agent_fields(tool, name, session, "ok", definition.auth_method(), &names);
                let approval_needed = changed_definition && !self.judge(name, session).await;
                (self.emit)("muya://gateway-agent-updated", json!({"server": name, "session": session, "fields": fields, "approvalNeeded": approval_needed}));
                Ok(self.agent_view(name).unwrap_or_else(|| json!({"name": name})))
            }
            Err(error) => {
                self.audit_agent_fields(tool, name, session, error.kind, auth, &names);
                Err(error)
            }
        }
    }
}

/// The add-style arguments that describe `definition` (what `agent_definition` would be given to build it).
fn describe(definition: &Definition) -> Result<serde_json::Map<String, Value>> {
    let mut args = serde_json::Map::new();
    args.insert("name".into(), json!(definition.name));
    match &definition.transport {
        Transport::Remote { url, auth } => {
            args.insert("url".into(), json!(url));
            let (secret, how) = match auth {
                Auth::None => return Ok(args),
                Auth::Bearer { vault_ref } => (vault_ref.clone(), "bearer".to_string()),
                Auth::Query { param, vault_ref } => (vault_ref.clone(), format!("query:{param}")),
                Auth::Headers { headers } if headers.len() == 1 => (headers[0].vault_ref.clone(), format!("header:{}", headers[0].name)),
                _ => return Err(Failure::bad("This server's login type cannot be edited by an agent.")),
            };
            args.insert("secret".into(), json!(secret));
            args.insert("sendAs".into(), json!(how));
        }
        Transport::Stdio { command, args: list } => {
            args.insert("program".into(), json!(command));
            args.insert("args".into(), json!(list));
            args.insert("sandboxPaths".into(), json!(definition.sandbox.paths));
            let env: serde_json::Map<String, Value> = definition.env_refs.iter().map(|e| (e.name.clone(), json!(e.vault_ref))).collect();
            args.insert("env".into(), Value::Object(env));
        }
    }
    Ok(args)
}

const UPDATE_KEYS: [&str; 9] = ["name", "url", "program", "args", "env", "secret", "sendAs", "enabled", "sandboxPaths"];

/// The definition, the enabled flag and the NAMES of the fields that change when `patch` is applied to `old`.
pub(super) fn plan_update(old: &Record, patch: &Value, secret_exists: &dyn Fn(&str) -> Result<bool>) -> Result<(Definition, bool, Vec<String>)> {
    let Some(map) = patch.as_object() else { return Err(Failure::bad("Arguments must be an object.")) };
    if let Some(unknown) = map.keys().find(|k| !UPDATE_KEYS.contains(&k.as_str())) {
        let hint = if unknown == "newName" || unknown == "new_name" { " A server cannot be renamed: remove it and add it again." } else { "" };
        return Err(Failure::bad(format!("`{}` is not an argument of mcp_update_server.{hint}", unknown.chars().take(40).collect::<String>())));
    }
    let current = describe(&old.definition)?;
    let mut merged = current.clone();
    let remote = current.contains_key("url");
    for key in ["url"] {
        if let Some(v) = map.get(key) {
            if !remote {
                return Err(Failure::bad("`url` applies to a remote server."));
            }
            merged.insert(key.into(), v.clone());
        }
    }
    for key in ["program", "args", "env", "sandboxPaths"] {
        if let Some(v) = map.get(key) {
            if remote {
                return Err(Failure::bad("`program`, `args`, `env` and `sandboxPaths` apply to a local server."));
            }
            merged.insert(key.into(), v.clone());
        }
    }
    if map.contains_key("secret") || map.contains_key("sendAs") {
        if !remote {
            return Err(Failure::bad("A local server gets credentials through `env` {VAR: secret name}."));
        }
        if map.get("sendAs").and_then(Value::as_str).map(str::trim) == Some("none") {
            if map.contains_key("secret") {
                return Err(Failure::bad("`sendAs: \"none\"` drops the credential: give no `secret`."));
            }
            merged.remove("secret");
            merged.remove("sendAs");
        } else {
            for key in ["secret", "sendAs"] {
                if let Some(v) = map.get(key) {
                    merged.insert(key.into(), v.clone());
                }
            }
        }
    }
    let enabled = match map.get("enabled") {
        None => old.enabled,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(Failure::bad("`enabled` must be true or false.")),
    };
    let definition = agent_definition(&Value::Object(merged.clone()), secret_exists)?;
    let mut fields = Vec::new();
    let differs = |keys: &[&str]| keys.iter().any(|k| merged.get(*k) != current.get(*k));
    if differs(&["url"]) {
        fields.push("url".to_string());
    }
    for key in ["program", "args", "env", "sandboxPaths"] {
        if differs(&[key]) {
            fields.push(key.to_string());
        }
    }
    if differs(&["secret", "sendAs"]) {
        fields.push("credential".to_string());
    }
    if enabled != old.enabled {
        fields.push("enabled".to_string());
    }
    Ok((definition, enabled, fields))
}

/// A remote server an agent adds may be on the internet or the internal network, never in a denied range (cloud
/// metadata, link-local, multicast, unspecified, reserved): an address literal or a name with any denied answer, or
/// no answer, is refused (the connection check would stop the request later; this refuses the definition itself).
/// `addresses` answers what a name resolves to. The operator's approval is the control for internal hosts.
/// Answers where the host is (`remote::network_here`) when it is allowed.
pub(super) fn host_verdict(url: &str, addresses: &dyn Fn(&str, u16) -> Vec<std::net::IpAddr>) -> Result<&'static str> {
    let refuse = || Failure::bad("An agent cannot add a server on a cloud metadata, link-local or reserved address, or one that does not resolve.");
    let parsed = remote::remote_endpoint(url)?;
    let host = parsed.host_str().ok_or_else(refuse)?.trim_matches(['[', ']']).to_string();
    let port = parsed.port_or_known_default().unwrap_or(443);
    let found: Vec<std::net::IpAddr> = match host.parse() {
        Ok(ip) => vec![ip],
        Err(_) => addresses(&host, port),
    };
    if found.is_empty() || found.iter().any(|ip| remote::denied(*ip)) {
        return Err(refuse());
    }
    Ok(remote::network_here(&found))
}

/// The host check of an add or edit; for a remote server, where the host is (None for a local program).
async fn check_agent_host(definition: &Definition) -> Result<Option<&'static str>> {
    let Transport::Remote { url, .. } = &definition.transport else { return Ok(None) };
    let host_port = remote::remote_endpoint(url)?;
    let host = host_port.host_str().unwrap_or("").trim_matches(['[', ']']).to_string();
    let port = host_port.port_or_known_default().unwrap_or(443);
    let resolved: Vec<std::net::IpAddr> = if host.parse::<std::net::IpAddr>().is_ok() {
        vec![]
    } else {
        resolve(&host, port).await
    };
    host_verdict(url, &|_, _| resolved.clone()).map(Some)
}

/// The address with its path, which on a shared host decides who receives the credential. Of a query only the names.
fn shown_address(url: &str) -> String {
    let Ok(mut u) = remote::remote_endpoint(url) else { return String::new() };
    let names: Vec<String> = u.query_pairs().map(|(k, _)| format!("{k}=…")).collect();
    u.set_query(None);
    u.set_fragment(None);
    if names.is_empty() { u.to_string() } else { format!("{u}?{}", names.join("&")) }
}

/// What the operator is asked to approve, for the Settings row: where it connects (never a value of
/// the query) or what it runs, and which vault secret NAMES it wants and how each is sent. Never a value.
pub(super) fn wants(definition: &Definition, network: Option<&str>) -> Value {
    let mut secrets: Vec<Value> = vec![];
    let mut add = |name: &str, how: String| secrets.push(json!({"name": name, "sendAs": how}));
    let target = match &definition.transport {
        Transport::Remote { url, auth } => {
            match auth {
                Auth::Bearer { vault_ref } => add(vault_ref, "bearer".into()),
                Auth::Headers { headers } => headers.iter().for_each(|h| add(&h.vault_ref, format!("header {}", h.name))),
                Auth::Query { param, vault_ref } => add(vault_ref, format!("query {param}")),
                Auth::Basic { username_ref, password_ref } => {
                    add(username_ref, "basic user".into());
                    add(password_ref, "basic password".into());
                }
                Auth::None | Auth::OAuth { .. } => {}
            }
            let host = remote::remote_endpoint(url).ok().and_then(|u| {
                u.host_str().map(|h| match u.port() { Some(p) => format!("{h}:{p}"), None => h.to_string() })
            });
            json!({"host": host.unwrap_or_default(), "address": shown_address(url), "network": network})
        }
        Transport::Stdio { command, args } => json!({"program": command, "args": args, "sandboxPaths": definition.sandbox.paths}),
    };
    for e in &definition.env_refs {
        add(&e.vault_ref, format!("env {}", e.name));
    }
    let mut out = target;
    out["secrets"] = json!(secrets);
    out
}

/// The system's answer for `host`, blocking: for the operator's Approve (the muyad RPC thread).
pub fn system_addresses(host: &str, port: u16) -> Vec<std::net::IpAddr> {
    use std::net::ToSocketAddrs;
    (host, port).to_socket_addrs().map(|a| a.map(|s| s.ip()).collect()).unwrap_or_default()
}

#[cfg(not(test))]
pub(super) async fn resolve(host: &str, port: u16) -> Vec<std::net::IpAddr> {
    tokio::net::lookup_host((host, port)).await.map(|a| a.map(|s| s.ip()).collect()).unwrap_or_default()
}

/// Unit tests do not touch the network: every name answers with one public address. What a name that resolves
/// elsewhere does is proven through `host_verdict` with injected answers.
#[cfg(test)]
pub(super) async fn resolve(_: &str, _: u16) -> Vec<std::net::IpAddr> {
    vec!["93.184.216.34".parse().unwrap()]
}
