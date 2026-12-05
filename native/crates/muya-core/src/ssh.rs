//! SSH connection manager — server targets, PSMP jump profiles, and CyberArk
//! connection metadata (PRD `ssh-cyberark`, Faz 1). Non-secret config persisted
//! to `~/.claude/muya-ssh-config.json`; passwords/keys NEVER live here (they are
//! in the encrypted store `credstore.rs` or brokered from CyberArk).
//!
//! Dedup rule (AC1.2): a server is unique by normalized `(host, port, username)`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CONFIG_VERSION: u32 = 1;
pub const DEFAULT_PORT: u16 = 22;

// ---------------------------------------------------------------------------
// Types (mirror PRD §6 data model; no secret fields)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct CredentialSource {
    /// "local" | "cyberark" | "prompt"
    pub kind: String,
    #[serde(
        rename = "localCredId",
        skip_serializing_if = "Option::is_none",
        default
    )]
    pub local_cred_id: Option<String>,
    #[serde(
        rename = "cyberarkAccountId",
        skip_serializing_if = "Option::is_none",
        default
    )]
    pub cyberark_account_id: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Server {
    #[serde(default)]
    pub id: String,
    pub label: String,
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    pub username: String,
    /// "direct" | "psmp"
    #[serde(rename = "connectionType")]
    pub connection_type: String,
    #[serde(
        rename = "psmpProfileId",
        skip_serializing_if = "Option::is_none",
        default
    )]
    pub psmp_profile_id: Option<String>,
    #[serde(rename = "credentialSource", default)]
    pub credential_source: CredentialSource,
    /// Per-server opt-in (default false): may the `muya-ssh` MCP broker expose
    /// this server to Claude agents (list + open by alias)? Secrets never cross
    /// to the agent regardless — this only gates visibility/open. Old config JSON
    /// lacking `agentAccess` deserializes to `false` (serde `default`).
    #[serde(rename = "agentAccess", default)]
    pub agent_access: bool,
    /// Provenance flag (default false): was this server created by a Claude agent
    /// via the `muya-ssh` broker's `add_server` op (vs. configured by the human in
    /// the UI)? Drives the "added by agent" badge so the operator scrutinizes an
    /// agent-chosen host before typing/attaching a credential (confused-deputy
    /// hardening, PRD D5). Old config JSON lacking `agentAdded` loads as `false`.
    #[serde(rename = "agentAdded", default)]
    pub agent_added: bool,
    /// Extra raw `ssh` CLI options inserted before the destination, e.g.
    /// `-X -L 8080:localhost:80 -J jump@host`. Split on whitespace (no shell).
    #[serde(
        rename = "sshOptions",
        skip_serializing_if = "Option::is_none",
        default
    )]
    pub ssh_options: Option<String>,
    #[serde(
        rename = "lastConnectedAt",
        skip_serializing_if = "Option::is_none",
        default
    )]
    pub last_connected_at: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Operator-assigned group so the Servers UI can show cards per group. Free text;
    /// empty = "Ungrouped". Old config JSON without it loads as empty.
    #[serde(default)]
    pub group: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct PsmpProfile {
    #[serde(default)]
    pub id: String,
    pub label: String,
    #[serde(rename = "psmpAddress")]
    pub psmp_address: String,
    #[serde(rename = "vaultUser")]
    pub vault_user: String,
    #[serde(rename = "userDelim", default = "at_delim")]
    pub user_delim: String,
    #[serde(rename = "paramDelim", default = "hash_delim")]
    pub param_delim: String,
    /// PRD `ssh-scp` — extra `-o KEY=VAL …` tokens (operator-authored, whitespace
    /// split, no shell) that `ssh_scp` appends for this profile's PSMP servers.
    /// The AGENT can never pass `-o` itself (hard-denied by `enforce_scp_arg_policy`);
    /// this is the ONLY way scp gets PSMP-required `-o` options, and only the
    /// operator can set it (UI form / config file). Absent in old config JSON ⇒
    /// `None` (serde `default`) — back-compat, no scpOptions applied.
    #[serde(
        rename = "scpOptions",
        skip_serializing_if = "Option::is_none",
        default
    )]
    pub scp_options: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct CyberarkConfig {
    #[serde(rename = "baseUrl")]
    pub base_url: String,
    /// Vault username used for PVWA logon (non-secret; persisted). The password is
    /// supplied per-session and never stored.
    #[serde(default)]
    pub username: String,
    #[serde(rename = "authMethod")]
    pub auth_method: String,
    #[serde(rename = "tlsVerify", default = "tls_default")]
    pub tls_verify: bool,
    #[serde(
        rename = "caCertPath",
        skip_serializing_if = "Option::is_none",
        default
    )]
    pub ca_cert_path: Option<String>,
    /// Where the logon username/password come from: "prompt" (session-only) or a
    /// stored credential (kind="local", localCredId). Reusing the store lets the
    /// operator avoid re-typing (operator request 2026-07-24, relaxes D2). The
    /// secret is pulled by Rust at logon time (Faz 3) — never revealed to JS.
    #[serde(rename = "credentialSource", default)]
    pub credential_source: CredentialSource,
}

#[derive(Serialize, Deserialize)]
pub struct SshConfig {
    #[serde(default = "config_version")]
    pub version: u32,
    #[serde(default)]
    pub servers: Vec<Server>,
    #[serde(rename = "psmpProfiles", default)]
    pub psmp_profiles: Vec<PsmpProfile>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub cyberark: Option<CyberarkConfig>,
}

impl Default for SshConfig {
    fn default() -> Self {
        SshConfig {
            version: CONFIG_VERSION,
            servers: vec![],
            psmp_profiles: vec![],
            cyberark: None,
        }
    }
}

pub fn default_port() -> u16 {
    DEFAULT_PORT
}
pub fn config_version() -> u32 {
    CONFIG_VERSION
}
pub fn at_delim() -> String {
    "@".into()
}
pub fn hash_delim() -> String {
    "#".into()
}
pub fn tls_default() -> bool {
    true
}

// ---------------------------------------------------------------------------
// Persistence
// ---------------------------------------------------------------------------

pub fn config_path_under(home: &str) -> PathBuf {
    Path::new(home).join(".claude/muya-ssh-config.json")
}

pub fn config_path() -> Result<PathBuf, String> {
    let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
    Ok(config_path_under(&home))
}

pub fn load_from(path: &Path) -> SshConfig {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_to(path: &Path, cfg: &SshConfig) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(cfg).map_err(|e| e.to_string())?;
    // Atomic temp+rename (PM3/R12), shared with credstore.
    crate::fsutil::atomic_write(path, &bytes)
}

pub fn load() -> Result<SshConfig, String> {
    load_strict(&config_path()?)
}

/// Like [`load_from`], but a file that exists and cannot be read or parsed is an error, not an empty config:
/// an agent must not conclude the operator has no servers (and a save must not overwrite them) because the
/// file is damaged. A missing file is a fresh install: empty.
pub fn load_strict(path: &Path) -> Result<SshConfig, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|e| format!("the SSH server list ({}) could not be read: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SshConfig::default()),
        Err(e) => Err(format!("the SSH server list ({}) could not be read: {e}", path.display())),
    }
}

pub fn save(cfg: &SshConfig) -> Result<(), String> {
    save_to(&config_path()?, cfg)
}

/// Load the on-disk SSH config for the broker's `add_server` op (agentic SSH).
/// Thin `pub(crate)` wrapper over the private `load()`.
pub fn load_config() -> Result<SshConfig, String> {
    load()
}

/// Persist the SSH config after an agent-side mutation (broker `add_server`).
/// Thin `pub(crate)` wrapper over the private `save()` (atomic temp+rename).
pub fn save_config(cfg: &SshConfig) -> Result<(), String> {
    save(cfg)
}

// ---------------------------------------------------------------------------
// Dedup + validation (pure, testable)
// ---------------------------------------------------------------------------

/// Normalized identity of a server for dedup: lowercased/trimmed host, port
/// (default 22), trimmed username. (AC1.2)
pub fn dedup_key(host: &str, port: u16, username: &str) -> (String, u16, String) {
    (
        host.trim().to_lowercase(),
        port,
        username.trim().to_string(),
    )
}

pub fn validate(server: &Server) -> Result<(), String> {
    if server.host.trim().is_empty() {
        return Err("host is required".into());
    }
    if server.username.trim().is_empty() {
        return Err("username is required".into());
    }
    // Never a valid host or user name, and it would turn the ssh destination into an
    // option (see `reject_injection`). Applies to human-entered servers too.
    if server.host.starts_with('-') || server.username.starts_with('-') {
        return Err("host and username must not start with '-'".into());
    }
    if server.port == 0 {
        return Err("port must be 1–65535".into());
    }
    if server.connection_type != "direct" && server.connection_type != "psmp" {
        return Err("connectionType must be 'direct' or 'psmp'".into());
    }
    if server.connection_type == "psmp"
        && server.psmp_profile_id.as_deref().unwrap_or("").is_empty()
    {
        return Err("a PSMP server needs a psmpProfileId".into());
    }
    Ok(())
}

/// Insert or update a server in `cfg`, enforcing the dedup rule. Returns the id.
/// New server (empty id) that collides with an existing one → Err. Edit (id set)
/// may keep its own key but must not collide with a *different* server.
pub fn upsert_server_in(cfg: &mut SshConfig, mut server: Server) -> Result<String, String> {
    if server.port == 0 {
        server.port = DEFAULT_PORT;
    }
    validate(&server)?;
    let key = dedup_key(&server.host, server.port, &server.username);
    let editing_id = if server.id.is_empty() {
        None
    } else {
        Some(server.id.clone())
    };

    let collision = cfg.servers.iter().any(|s| {
        dedup_key(&s.host, s.port, &s.username) == key && Some(&s.id) != editing_id.as_ref()
    });
    if collision {
        return Err(format!(
            "a server for {}@{}:{} already exists (duplicate)",
            key.2, key.0, key.1
        ));
    }

    match editing_id {
        Some(id) => {
            let slot = cfg
                .servers
                .iter_mut()
                .find(|s| s.id == id)
                .ok_or("server not found")?;
            // preserve id + lastConnectedAt unless caller supplied a new one
            let last = slot.last_connected_at.clone();
            *slot = server;
            slot.id = id.clone();
            if slot.last_connected_at.is_none() {
                slot.last_connected_at = last;
            }
            Ok(id)
        }
        None => {
            server.id = crate::fsutil::new_id();
            let id = server.id.clone();
            cfg.servers.push(server);
            Ok(id)
        }
    }
}

/// Reject values an agent could use to smuggle argv/`user@host` injection into the
/// `ssh` invocation. A host/username must be a single, plain token: non-empty and
/// free of whitespace, control chars, newlines, and `@` (which would let an agent
/// rewrite the `user@host` destination — e.g. `host="h -oProxyCommand=..."` or
/// `username="u@evil"`). This is load-bearing: everything downstream trusts these
/// are inert tokens placed verbatim into the ssh destination.
pub fn reject_injection(field: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("{field} is required"));
    }
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "{field} must not contain whitespace or control characters"
        ));
    }
    if value.contains('@') {
        return Err(format!("{field} must not contain '@'"));
    }
    // A leading '-' would make `-oProxyCommand=…@host` an ssh/scp OPTION (local RCE on
    // the Muya host); `${IFS}` gets around the whitespace rule, so this check is needed.
    if value.starts_with('-') {
        return Err(format!("{field} must not start with '-'"));
    }
    Ok(())
}

/// Create a server ON BEHALF OF a Claude agent (broker `add_server` op). Structural
/// guardrails (PRD `ssh-agent-add-server`, operator-overridden D1):
///   * host + username are validated as inert tokens (`check_agent_target`) — no
///     whitespace/control/leading `-`, and no delimiter that would rewrite the
///     destination (`@` for direct; the profile's delimiters for PSMP).
///   * `connection_type` is `"direct"` unless `psmp_profile` names a profile the
///     OPERATOR defined (PRD `ssh-agent-psmp`); an agent can never author a profile.
///   * `ssh_options` is FORCED `None` — agents never get raw ssh flags
///     (`-o ProxyCommand=` would be local RCE on the Muya host).
///   * `agent_access = true` (the agent may use what it added) and
///     `agent_added = true` (provenance → UI badge).
///   * CREATE-ONLY via `upsert_server_in`: a collision with an existing server
///     (especially a human-configured one) returns `Err` — an agent can NEVER
///     overwrite an existing server.
/// `credential_ref` (operator-approved): when `Some`, the server binds
/// `credentialSource = {kind:"local", localCredId: <ref>}` where `<ref>` is a
/// secret NAME (or id) resolved at connect time by `secret_for_ref`. When `None`
/// the server is `{kind:"prompt"}` (the human types the password). The secret value
/// is NEVER stored here — only the reference. Returns the alias (label, else id).
pub fn agent_add_server_in(
    cfg: &mut SshConfig,
    label: &str,
    host: &str,
    username: &str,
    port: Option<u16>,
    credential_ref: Option<String>,
    psmp_profile: Option<&str>,
) -> Result<String, String> {
    agent_add_server_grouped_in(cfg, label, host, username, port, credential_ref, psmp_profile, None)
}

/// [`agent_add_server_in`] with the Servers-page `group` (free text, empty = Ungrouped).
#[allow(clippy::too_many_arguments)]
pub fn agent_add_server_grouped_in(
    cfg: &mut SshConfig,
    label: &str,
    host: &str,
    username: &str,
    port: Option<u16>,
    credential_ref: Option<String>,
    psmp_profile: Option<&str>,
    group: Option<&str>,
) -> Result<String, String> {
    let port = port.unwrap_or(DEFAULT_PORT);
    if port == 0 {
        return Err("port must be 1–65535".into());
    }
    let psmp_profile_id = match psmp_profile.filter(|p| !p.trim().is_empty()) {
        Some(name) => Some(find_psmp_profile(cfg, name)?.id.clone()),
        None => None,
    };
    check_agent_target(cfg, host, username, psmp_profile_id.as_deref())?;

    let server = Server {
        id: String::new(),
        label: label.trim().to_string(),
        host: host.trim().to_string(),
        port,
        username: username.trim().to_string(),
        // PSMP only through a profile the OPERATOR defined — the profile decides where
        // the vault password goes, and the agent can only name one, never author it.
        connection_type: if psmp_profile_id.is_some() {
            "psmp"
        } else {
            "direct"
        }
        .into(),
        psmp_profile_id,
        credential_source: agent_credential_source(credential_ref.as_deref()),
        agent_access: true, // the agent may use what it added
        ssh_options: None,  // forced — agents never get raw ssh flags (`-o ProxyCommand=`)
        last_connected_at: None,
        tags: vec![],
        group: group.map(|g| g.trim().to_string()).unwrap_or_default(),
        agent_added: true,
    };

    // CREATE-ONLY dedup: collision (esp. with a human server) → Err, no overwrite.
    let id = upsert_server_in(cfg, server)?;
    let alias = alias_for(cfg, &id);

    let cred_desc = credential_ref
        .as_deref()
        .filter(|r| !r.trim().is_empty())
        .unwrap_or("prompt");
    crate::debuglog::log(&format!(
        "agent added ssh server {alias} ({}, credential={cred_desc})",
        describe_target(cfg, &id)
    ));
    Ok(alias)
}

/// What an agent may change on a server it added (`ssh_update_server`). `None` leaves
/// the field as it is. `credential: Some("")` goes back to the operator typing the
/// password; `psmp_profile: Some("")` (or "none"/"direct") makes it a direct server.
#[derive(Default)]
pub struct AgentServerEdit {
    pub label: Option<String>,
    pub host: Option<String>,
    pub username: Option<String>,
    pub port: Option<u16>,
    pub credential: Option<String>,
    pub psmp_profile: Option<String>,
    /// Servers-page group; `Some("")` = Ungrouped.
    pub group: Option<String>,
}

/// Change a server ON BEHALF OF a Claude agent — any entry, the operator's included (the operator
/// decided agents manage servers like the operator does). Same validation as
/// `agent_add_server_in`. An agent-added entry stays agent-shaped (`agent_access`, no
/// `ssh_options`); an operator entry keeps its own flags and options. Every credential change is
/// written to the debug log (audit). Returns the (possibly renamed) alias.
pub fn agent_update_server_in(
    cfg: &mut SshConfig,
    id: &str,
    edit: AgentServerEdit,
) -> Result<String, String> {
    let current = cfg
        .servers
        .iter()
        .find(|s| s.id == id)
        .ok_or("server not found")?
        .clone();
    let mut next = current.clone();
    if let Some(label) = edit.label {
        next.label = label.trim().to_string();
    }
    if let Some(host) = edit.host {
        next.host = host.trim().to_string();
    }
    if let Some(username) = edit.username {
        next.username = username.trim().to_string();
    }
    if let Some(port) = edit.port {
        if port == 0 {
            return Err("port must be 1–65535".into());
        }
        next.port = port;
    }
    if let Some(g) = edit.group.as_deref() {
        next.group = g.trim().to_string();
    }
    if let Some(cred) = edit.credential.as_deref() {
        next.credential_source = agent_credential_source(Some(cred));
    }
    if let Some(profile) = edit.psmp_profile.as_deref() {
        let p = profile.trim();
        if p.is_empty() || p.eq_ignore_ascii_case("none") || p.eq_ignore_ascii_case("direct") {
            next.connection_type = "direct".into();
            next.psmp_profile_id = None;
        } else {
            next.connection_type = "psmp".into();
            next.psmp_profile_id = Some(find_psmp_profile(cfg, p)?.id.clone());
        }
    }
    check_agent_target(
        cfg,
        &next.host,
        &next.username,
        next.psmp_profile_id.as_deref(),
    )?;
    // An agent-added entry stays agent-shaped; an operator entry keeps its own flags and options.
    if current.agent_added {
        next.agent_added = true;
        next.agent_access = true;
        next.ssh_options = None;
    }

    let cred_before = current.credential_source.local_cred_id.clone();
    let cred_after = next.credential_source.local_cred_id.clone();
    let (host_before, host_after) = (current.host.clone(), next.host.clone());
    upsert_server_in(cfg, next)?;
    let alias = alias_for(cfg, id);
    // Audit: every credential -> host change is recorded (names only, never values).
    if cred_before != cred_after || host_before != host_after {
        crate::debuglog::log(&format!(
            "audit: ssh server {alias} credential {:?} -> {:?}, host {host_before} -> {host_after}",
            cred_before, cred_after
        ));
    }
    crate::debuglog::log(&format!(
        "agent updated ssh server {alias} ({})",
        describe_target(cfg, id)
    ));
    Ok(alias)
}

/// Remove a server ON BEHALF OF an agent (any entry, like the operator). Logged.
pub fn agent_remove_server_in(cfg: &mut SshConfig, id: &str) -> Result<String, String> {
    let alias = alias_for(cfg, id);
    let before = cfg.servers.len();
    cfg.servers.retain(|s| s.id != id);
    if cfg.servers.len() == before {
        return Err("server not found".into());
    }
    crate::debuglog::log(&format!("audit: agent removed ssh server {alias}"));
    Ok(alias)
}

/// A PSMP profile as an agent may see it: the name to pass back as `psmpProfile`
/// and the proxy address. Never the vault user or the delimiters.
#[derive(Serialize, Debug, PartialEq)]
pub struct AgentPsmpProfile {
    pub name: String,
    #[serde(rename = "psmpAddress")]
    pub psmp_address: String,
}

pub fn agent_psmp_profiles(cfg: &SshConfig) -> Vec<AgentPsmpProfile> {
    cfg.psmp_profiles
        .iter()
        .map(|p| AgentPsmpProfile {
            name: profile_name(p),
            psmp_address: p.psmp_address.clone(),
        })
        .collect()
}

/// The name a profile goes by for agents: its label, else its id.
pub fn profile_name(p: &PsmpProfile) -> String {
    if p.label.trim().is_empty() {
        p.id.clone()
    } else {
        p.label.clone()
    }
}

/// Resolve the profile an agent named — by label (case-insensitive) or id. The error
/// lists the names that do exist, so the agent can correct itself.
pub fn find_psmp_profile<'a>(cfg: &'a SshConfig, name: &str) -> Result<&'a PsmpProfile, String> {
    let name = name.trim();
    cfg.psmp_profiles
        .iter()
        .find(|p| p.id == name || p.label.trim().eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            if cfg.psmp_profiles.is_empty() {
                format!(
                    "no PSMP profile named '{name}' — none are set up. The operator adds \
                     PSMP profiles in Muya's SSH page."
                )
            } else {
                let names: Vec<String> = cfg.psmp_profiles.iter().map(profile_name).collect();
                format!(
                    "no PSMP profile named '{name}'. Available: {}",
                    names.join(", ")
                )
            }
        })
}

/// Validate an agent-supplied target. Direct: `reject_injection` (no `@`). PSMP: the
/// values are interpolated into `vaultUser@targetUser@targetAddress@psmpAddress`, so
/// a profile delimiter inside one would shift every later segment. The target user
/// may carry `#` (CyberArk domain accounts, `user#corp.local`) unless `#` is the
/// user delimiter itself; the host may carry neither delimiter (`#` there means port).
pub fn check_agent_target(
    cfg: &SshConfig,
    host: &str,
    username: &str,
    psmp_profile_id: Option<&str>,
) -> Result<(), String> {
    let Some(pid) = psmp_profile_id else {
        reject_injection("host", host)?;
        return reject_injection("username", username);
    };
    let profile = cfg
        .psmp_profiles
        .iter()
        .find(|p| p.id == pid)
        .ok_or("PSMP profile not found")?;
    let ud = if profile.user_delim.is_empty() {
        "@"
    } else {
        profile.user_delim.as_str()
    };
    let pd = if profile.param_delim.is_empty() {
        "#"
    } else {
        profile.param_delim.as_str()
    };
    reject_plain_token("host", host)?;
    for d in ["@", ud, pd] {
        if host.contains(d) {
            return Err(format!(
                "host must not contain '{d}' — give only the target address"
            ));
        }
    }
    reject_plain_token("username", username)?;
    if username.contains(ud) {
        return Err(format!(
            "username must not contain '{ud}' — give only the target account (e.g. 'root' \
             or 'user#domain'); Muya adds the vault user and PSMP address from the profile"
        ));
    }
    Ok(())
}

/// Non-empty, one token, no control chars, no leading '-' (it would become an ssh
/// option). The '@' rule is separate: it depends on direct vs PSMP.
pub fn reject_plain_token(field: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("{field} is required"));
    }
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "{field} must not contain whitespace or control characters"
        ));
    }
    if value.starts_with('-') {
        return Err(format!("{field} must not start with '-'"));
    }
    Ok(())
}

pub fn agent_credential_source(credential_ref: Option<&str>) -> CredentialSource {
    match credential_ref {
        Some(r) if !r.trim().is_empty() => CredentialSource {
            kind: "local".into(),
            local_cred_id: Some(r.trim().to_string()),
            cyberark_account_id: None,
        },
        _ => CredentialSource {
            kind: "prompt".into(),
            ..Default::default()
        },
    }
}

pub fn alias_for(cfg: &SshConfig, id: &str) -> String {
    cfg.servers
        .iter()
        .find(|s| s.id == id)
        .map(|s| {
            if s.label.trim().is_empty() {
                s.id.clone()
            } else {
                s.label.clone()
            }
        })
        .unwrap_or_else(|| id.to_string())
}

/// `user@host:port` or `psmp:<profile> user@host:port` for the audit log.
pub fn describe_target(cfg: &SshConfig, id: &str) -> String {
    let Some(s) = cfg.servers.iter().find(|s| s.id == id) else {
        return id.to_string();
    };
    let base = format!("{}@{}:{}", s.username, s.host, s.port);
    match s
        .psmp_profile_id
        .as_deref()
        .and_then(|pid| cfg.psmp_profiles.iter().find(|p| p.id == pid))
    {
        Some(p) => format!("psmp:{} {base}", profile_name(p)),
        None => base,
    }
}

// ---------------------------------------------------------------------------
// Tauri commands
// ---------------------------------------------------------------------------

/// The command to spawn for a connection. NO secret is ever placed in `args`
/// (PSMP injects the credential; direct password is injected via PTY later).
#[derive(Serialize)]
pub struct ConnectCommand {
    pub program: String,
    pub args: Vec<String>,
    /// Direct connections whose credential comes from the store/CyberArk need the
    /// password injected into the PTY after the prompt (Faz 2 PTY layer). PSMP and
    /// "prompt" sources do not.
    #[serde(rename = "needsPasswordInjection")]
    pub needs_password_injection: bool,
}

/// Extra user-supplied ssh options, whitespace-split into individual args (no
/// shell interpretation). Inserted before the destination. Empty when unset.
pub fn extra_ssh_opts(server: &Server) -> Vec<String> {
    server
        .ssh_options
        .as_deref()
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Root holding every Muya instance's ControlMaster sockets: `~/.claude/muya-cm/`.
pub fn control_master_base() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    format!("{home}/.claude/muya-cm")
}

/// THIS process's ControlMaster socket dir (0700): `~/.claude/muya-cm/<pid>/`. `%C`
/// (ssh's hash of the connection params) names each socket, so `ssh_run` and
/// interactive `ssh_open` to the SAME server share ONE master connection — the agent
/// reuses it instead of reconnecting/re-authing per command (CyberArk PSMP documents
/// this for password auth).
///
/// Per-instance on purpose. All instances used to share one flat directory, and the
/// startup sweep closed every socket in it — so launching a second Muya (a dev build,
/// a test build, a second copy) tore down the first one's live PSMP masters, each of
/// which costs the operator an OTP to re-establish. Found 2026-09-30.
pub fn control_master_dir() -> String {
    format!("{}/{}", control_master_base(), std::process::id())
}

/// Ensure this process's ControlMaster socket dir exists, private (0700). ssh does NOT
/// create the ControlPath parent, so this must run before any connection. Idempotent.
pub fn ensure_control_master_dir() {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    for dir in [control_master_base(), control_master_dir()] {
        if std::fs::create_dir_all(&dir).is_ok() {
            #[cfg(unix)]
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
    }
}

/// Is `pid` a running process? `kill(pid, 0)` probes without signalling; EPERM still
/// means "exists" (someone else's process).
pub fn process_alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    let r = unsafe { libc::kill(pid, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Ask every master in `dir` to exit (`ssh -O exit`), unlink what remains, drop the dir.
pub fn close_masters_in(dir: &std::path::Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            // The host arg is nominal when ControlPath points straight at the socket.
            let _ = std::process::Command::new("ssh")
                .args(["-O", "exit", "-o"])
                .arg(format!("ControlPath={}", path.to_string_lossy()))
                .arg("muya-cm-sweep")
                .output();
            let _ = std::fs::remove_file(&path);
        }
    }
    let _ = std::fs::remove_dir(dir);
}

/// Which per-instance dirs under `base` belong to dead processes. Pure over `alive`
/// so the ownership rule is testable without spawning anything. Loose files at the
/// top level (the pre-per-instance layout) are never selected: their owner can't be
/// known, and it may be a running older Muya.
pub fn stale_master_dirs(
    base: &std::path::Path,
    own_pid: u32,
    alive: impl Fn(u32) -> bool,
) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(base) else {
        return vec![];
    };
    entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            (pid != own_pid && !alive(pid)).then(|| e.path())
        })
        .collect()
}

/// Startup: close the masters of Muya instances that are gone. ControlPersist does NOT
/// reap PSMP masters (they aren't idle), so a dead-for-reuse master from a previous run
/// would otherwise linger and lock that alias (operator saw a 43-min one). Masters of
/// a RUNNING instance are never touched. Best-effort — never fails startup.
pub fn sweep_control_master_sockets() {
    let base = control_master_base();
    for dir in stale_master_dirs(
        std::path::Path::new(&base),
        std::process::id(),
        process_alive,
    ) {
        close_masters_in(&dir);
    }
}

/// Quit: close this instance's own masters, so a clean exit leaves nothing behind.
pub fn close_own_control_masters() {
    close_masters_in(std::path::Path::new(&control_master_dir()));
}

/// The three `-o` options that turn on connection reuse. Pure — the socket dir is
/// passed in so the builder stays testable. `ControlMaster=auto` makes the first
/// connection the master and later ones reuse it; `ControlPersist=10m` keeps the
/// master alive briefly after the last command so a burst reuses it.
pub fn control_master_opts(cm_dir: &str) -> Vec<String> {
    vec![
        "-o".to_string(),
        "ControlMaster=auto".to_string(),
        "-o".to_string(),
        format!("ControlPath={cm_dir}/%C"),
        "-o".to_string(),
        "ControlPersist=10m".to_string(),
    ]
}

/// Explicitly DISABLE connection reuse. Used for PSMP: multiplexing is proven to fail
/// there (PSMP binds one audited session to one connection — a reused channel skips its
/// "allowed pid" handshake → "Invalid session state"; worse, the master stays alive so
/// ControlPersist never reaps it and the broken socket locks the alias). `ControlMaster=no`
/// alone is NOT enough — ssh would still USE an existing socket — so `ControlPath=none`
/// too, forcing a fresh connection every time (operator-proven, 2026-08-15). L41.
pub fn control_master_disabled_opts() -> Vec<String> {
    vec![
        "-o".to_string(),
        "ControlMaster=no".to_string(),
        "-o".to_string(),
        "ControlPath=none".to_string(),
    ]
}

/// Whether the connection needs the credential injected into the PTY after the
/// password prompt (stored or CyberArk source). "prompt" lets the user type it.
pub fn needs_injection(server: &Server) -> bool {
    matches!(server.credential_source.kind.as_str(), "local" | "cyberark")
}

/// Build the `ssh` invocation for a server (pure, testable). PSMP syntax
/// (verified 2026-07-24): `vaultUser@targetUser@targetAddress[#port]@psmpAddress`
/// with configurable `@`/`#` delimiters. Direct: `ssh [-p port] [opts] user@host`.
pub fn build_connect_command(
    server: &Server,
    psmp: Option<&PsmpProfile>,
) -> Result<ConnectCommand, String> {
    if server.connection_type == "psmp" {
        let p = psmp.ok_or("PSMP server has no profile")?;
        let ud: &str = if p.user_delim.is_empty() {
            "@"
        } else {
            p.user_delim.as_str()
        };
        let pd: &str = if p.param_delim.is_empty() {
            "#"
        } else {
            p.param_delim.as_str()
        };
        let target = if server.port == DEFAULT_PORT {
            server.host.clone()
        } else {
            format!("{}{}{}", server.host, pd, server.port)
        };
        // vaultUser@targetUser@targetAddress@psmpAddress — a single ssh destination arg.
        let dest = format!(
            "{vu}{ud}{tu}{ud}{ta}{ud}{px}",
            vu = p.vault_user,
            tu = server.username,
            ta = target,
            px = p.psmp_address,
            ud = ud
        );
        // PSMP: reuse is DISABLED (proven to fail — see control_master_disabled_opts).
        // Each PSMP command gets a fresh connection; efficiency comes from batching many
        // commands into one connection (ssh_run `commands: []`), not multiplexing. L41.
        let mut args = extra_ssh_opts(server);
        args.extend(control_master_disabled_opts());
        args.push("--".to_string());
        args.push(dest);
        return Ok(ConnectCommand {
            program: "ssh".into(),
            args,
            needs_password_injection: needs_injection(server),
        });
    }
    // direct
    let mut args = Vec::new();
    if server.port != DEFAULT_PORT {
        args.push("-p".to_string());
        args.push(server.port.to_string());
    }
    args.extend(extra_ssh_opts(server));
    args.extend(control_master_opts(&control_master_dir()));
    // `--`: whatever follows is the destination, never an option — even for a server
    // saved before names starting with '-' were rejected.
    args.push("--".to_string());
    args.push(format!("{}@{}", server.username, server.host));
    Ok(ConnectCommand {
        program: "ssh".into(),
        args,
        needs_password_injection: needs_injection(server),
    })
}


/// Build the base `ssh` invocation for a server, resolving its PSMP profile from
/// the on-disk config. Public for the SSH Agent Broker's `ssh_run` (Faz 2), which
/// appends the remote command as one more argv element. No secret is included;
/// `needs_password_injection` tells the caller whether a password must be injected.
pub fn connect_command_for(server: &Server) -> Result<ConnectCommand, String> {
    let cfg = load()?;
    let psmp = server
        .psmp_profile_id
        .as_ref()
        .and_then(|pid| cfg.psmp_profiles.iter().find(|p| &p.id == pid));
    build_connect_command(server, psmp)
}

// ---------------------------------------------------------------------------
// SCP command building (PRD `ssh-scp`) — reuses the same server/PSMP config as
// `build_connect_command`, but never lets the agent supply `-o`/port-in-dest:
// Muya alone assembles the destination string and any `-o` options.
// ---------------------------------------------------------------------------

/// Explicit transfer direction — NEVER inferred from argument order/shape (a
/// mistaken inference could turn a download into an upload of the wrong file, or
/// vice versa). The broker parses the agent's `direction` string into this enum
/// before any path is touched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScpDirection {
    Upload,
    Download,
}

/// The `scp` invocation to run. Like `ConnectCommand`, NEVER carries a secret —
/// the credential (when needed) is injected into the PTY by `run_with_injection`,
/// exactly as `ssh_run` does.
pub struct ScpCommand {
    pub program: String,
    pub args: Vec<String>,
    pub needs_password_injection: bool,
}

/// Build the `scp` argv for one transfer (PURE, testable). `extra_args` MUST
/// already be policed by the caller (`enforce_scp_arg_policy` in `broker.rs`) —
/// this function does not re-validate flags, only assembles the command.
/// `local_path` MUST already be guardrail-checked (`local_guard::resolve_local_scp_path`)
/// — this function trusts it verbatim.
///
/// PSMP destination (verified against `docs.cyberark.com`, PRD AC5): SCP has no
/// `#`-delimited "extra params" syntax the way an interactive `ssh` PSMP session
/// does, so the login is ONLY `vaultUser@targetUser@targetAddress` (an `@` chain),
/// passed as `-o User=` with `psmpAddress` as the host operand, and a non-default
/// port is passed via `-P`, never embedded in the dest.
pub fn build_scp_command(
    server: &Server,
    psmp: Option<&PsmpProfile>,
    direction: ScpDirection,
    local_path: &str,
    remote_path: &str,
    recursive: bool,
    extra_args: &[String],
) -> Result<ScpCommand, String> {
    let mut args: Vec<String> = Vec::new();
    // Muya-owned diagnostics option — mirrors `assemble_run_args`'s forced
    // `-o LogLevel=ERROR` so verbose ssh/scp chatter can't leak into captured
    // output. Always first, before anything agent- or profile-supplied.
    args.push("-o".to_string());
    args.push("LogLevel=ERROR".to_string());

    // When Muya injects a stored/CyberArk password, force password auth by disabling
    // pubkey. Otherwise scp tries publickey FIRST and, against a PSMP proxy that
    // offers (publickey, keyboard-interactive), the connection is closed with
    // "Permission denied (publickey,keyboard-interactive)" / exit 255 BEFORE the
    // "Vault Password:" prompt ever appears for PTY injection. ssh_run works because
    // the operator put this in the server's ssh_options; the scp builder never
    // inherited it (operator-diagnosed against a real PSMP, 2026-08-05). (L33)
    if needs_injection(server) {
        args.push("-o".to_string());
        args.push("PubkeyAuthentication=no".to_string());
    }

    let dest_spec = if server.connection_type == "psmp" {
        let p = psmp.ok_or("PSMP server has no profile")?;
        // Force the LEGACY scp protocol through PSMP. OpenSSH 9.0+ made scp use the
        // SFTP subsystem by default; CyberArk PSMP proxies the legacy scp/exec channel
        // (the same one ssh_run uses — which is why ssh_run works) but not the SFTP
        // subsystem, so a default scp fails through PSMP (exit 255 / SFTP-negotiation
        // timeout / exit 1). `-O` restores the exec-based protocol PSMP understands.
        // Operator-diagnosed against a real PSMP, 2026-08-06. (L35)
        args.push("-O".to_string());
        if server.port != DEFAULT_PORT {
            args.push("-P".to_string());
            args.push(server.port.to_string());
        }
        // The PSMP user goes in `-o User=`, not the operand: scp's legacy download path rejects a source user
        // containing `#` (AD `user#domain`) with "invalid user name"; ssh takes it as is. First -o wins, so before scpOptions.
        args.push("-o".to_string());
        // ssh %-expands a User option (an operand is not): double any `%` so the login is sent as written.
        let login = format!("{}@{}@{}", p.vault_user, server.username, server.host).replace('%', "%%");
        args.push(format!("User={login}"));
        // Operator-authored `-o KEY=VAL …` for this PSMP profile ONLY — the agent
        // never supplies `-o` (hard-denied in enforce_scp_arg_policy).
        if let Some(opts) = p.scp_options.as_deref() {
            for tok in opts.split_whitespace() {
                args.push(tok.to_string());
            }
        }
        p.psmp_address.clone()
    } else {
        if server.port != DEFAULT_PORT {
            args.push("-P".to_string());
            args.push(server.port.to_string());
        }
        format!("{}@{}", server.username, server.host)
    };

    if recursive {
        args.push("-r".to_string());
    }
    // Agent-supplied flags — ALREADY policed by `enforce_scp_arg_policy` before
    // this function is called (fail-closed: `-o/-F/-i/-S/-P` never reach here).
    args.extend(extra_args.iter().cloned());

    let (src, dst) = match direction {
        ScpDirection::Upload => (local_path.to_string(), format!("{dest_spec}:{remote_path}")),
        ScpDirection::Download => (format!("{dest_spec}:{remote_path}"), local_path.to_string()),
    };
    // `--`: operands only from here (a local path or destination can't become a flag).
    args.push("--".to_string());
    args.push(src);
    args.push(dst);

    Ok(ScpCommand {
        program: "scp".into(),
        args,
        needs_password_injection: needs_injection(server),
    })
}

/// Resolve `server`'s PSMP profile from on-disk config (if any) and build the
/// `scp` argv. Public for the SSH Agent Broker's `ssh_scp` (`broker.rs::handle_scp`).
pub fn scp_command_for(
    server: &Server,
    direction: ScpDirection,
    local_path: &str,
    remote_path: &str,
    recursive: bool,
    extra_args: &[String],
) -> Result<ScpCommand, String> {
    let cfg = load()?;
    let psmp = server
        .psmp_profile_id
        .as_ref()
        .and_then(|pid| cfg.psmp_profiles.iter().find(|p| &p.id == pid));
    build_scp_command(
        server,
        psmp,
        direction,
        local_path,
        remote_path,
        recursive,
        extra_args,
    )
}

pub fn ssh_build_connect_cmd(id: String) -> Result<ConnectCommand, String> {
    let cfg = load()?;
    let server = cfg
        .servers
        .iter()
        .find(|s| s.id == id)
        .ok_or("server not found")?;
    let psmp = server
        .psmp_profile_id
        .as_ref()
        .and_then(|pid| cfg.psmp_profiles.iter().find(|p| &p.id == pid));
    build_connect_command(server, psmp)
}

pub fn ssh_get_config() -> Result<SshConfig, String> {
    load()
}

pub fn ssh_list_servers() -> Result<Vec<Server>, String> {
    Ok(load()?.servers)
}

pub fn ssh_upsert_server(server: Server) -> Result<String, String> {
    let mut cfg = load()?;
    let id = upsert_server_in(&mut cfg, server)?;
    save(&cfg)?;
    Ok(id)
}

pub fn ssh_remove_server(id: String) -> Result<(), String> {
    let mut cfg = load()?;
    let before = cfg.servers.len();
    cfg.servers.retain(|s| s.id != id);
    if cfg.servers.len() == before {
        return Err("server not found".into());
    }
    save(&cfg)
}

/// Reject a PSMP profile that cannot produce a usable destination.
///
/// The connect string is assembled by interpolation —
/// `vaultUser<delim>targetUser<delim>targetAddress<delim>psmpAddress` (see
/// `psmp_destination`). Nothing downstream re-parses it, so a delimiter sitting
/// INSIDE one of the fields silently shifts every following segment: ssh then
/// dials a destination nobody wrote, and the operator gets an opaque login
/// failure with a correct-looking profile on screen. Whitespace does the same to
/// argv. Emptiness was the only thing checked before.
///
/// Validated against the profile's OWN delimiter rather than a hardcoded '@',
/// because `userDelim` exists precisely so a site can use something else — and
/// on such a site an '@' inside the vault user is perfectly legitimate.
pub fn validate_psmp_profile(profile: &PsmpProfile) -> Result<(), String> {
    let delim = if profile.user_delim.is_empty() {
        "@"
    } else {
        profile.user_delim.as_str()
    };
    for (field, value) in [
        ("vaultUser", &profile.vault_user),
        ("psmpAddress", &profile.psmp_address),
    ] {
        if value.trim().is_empty() {
            return Err(format!("{field} is required"));
        }
        if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(format!(
                "{field} must not contain whitespace or control characters"
            ));
        }
        if value.contains(delim) {
            return Err(format!(
                "{field} must not contain the user delimiter '{delim}' — enter only the \
                 {field} itself, not a full destination string"
            ));
        }
    }
    Ok(())
}

/// Validate + upsert, split out from the command so a test can drive the REAL
/// save path against a temp config. Testing `validate_psmp_profile` on its own
/// proves the rule but not that anything calls it — unwiring the check left
/// those tests green, which is how this split came about.
pub fn upsert_psmp_profile_in(
    cfg: &mut SshConfig,
    mut profile: PsmpProfile,
) -> Result<String, String> {
    validate_psmp_profile(&profile)?;
    if profile.id.is_empty() {
        profile.id = crate::fsutil::new_id();
        let id = profile.id.clone();
        cfg.psmp_profiles.push(profile);
        Ok(id)
    } else {
        let id = profile.id.clone();
        match cfg.psmp_profiles.iter_mut().find(|p| p.id == id) {
            Some(slot) => *slot = profile,
            None => cfg.psmp_profiles.push(profile),
        }
        Ok(id)
    }
}

pub fn ssh_upsert_psmp_profile(profile: PsmpProfile) -> Result<String, String> {
    let mut cfg = load()?;
    let id = upsert_psmp_profile_in(&mut cfg, profile)?;
    save(&cfg)?;
    Ok(id)
}

pub fn ssh_remove_psmp_profile(id: String) -> Result<(), String> {
    let mut cfg = load()?;
    // Refuse if a server still references this profile.
    if cfg
        .servers
        .iter()
        .any(|s| s.psmp_profile_id.as_deref() == Some(id.as_str()))
    {
        return Err("PSMP profile is in use by a server".into());
    }
    cfg.psmp_profiles.retain(|p| p.id != id);
    save(&cfg)
}

/// Persist CyberArk connection metadata (URL/method/TLS). NO password (§9).
pub fn ssh_set_cyberark_config(config: CyberarkConfig) -> Result<(), String> {
    if config.base_url.trim().is_empty() {
        return Err("baseUrl is required".into());
    }
    let mut cfg = load()?;
    cfg.cyberark = Some(config);
    save(&cfg)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Drop the ControlMaster `-o` options so destination/port/opts-ordering assertions
    /// stay focused. ControlMaster presence is covered by its own test below.
    fn without_cm(args: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < args.len() {
            if args[i] == "-o"
                && i + 1 < args.len()
                && (args[i + 1].starts_with("ControlMaster=")
                    || args[i + 1].starts_with("ControlPath=")
                    || args[i + 1].starts_with("ControlPersist="))
            {
                i += 2;
            } else {
                out.push(args[i].clone());
                i += 1;
            }
        }
        out
    }

    // A second Muya must never close a running instance's masters (each PSMP master
    // costs an OTP). Only dirs whose owning process is gone are swept; loose legacy
    // sockets at the top level are left alone.
    #[test]
    fn sweep_selects_only_dirs_of_dead_instances() {
        let base = tempfile::tempdir().unwrap();
        for d in ["100", "200", "300"] {
            std::fs::create_dir(base.path().join(d)).unwrap();
        }
        std::fs::create_dir(base.path().join("not-a-pid")).unwrap();
        std::fs::write(base.path().join("legacy-socket"), b"").unwrap();
        let alive = |pid: u32| pid == 200; // 200 is a running instance
        let mut stale: Vec<String> = stale_master_dirs(base.path(), 300, alive)
            .into_iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        stale.sort();
        assert_eq!(stale, vec!["100"]); // not 200 (alive), not 300 (us), not legacy files
    }

    #[test]
    fn this_process_is_alive_and_a_bogus_pid_is_not() {
        assert!(process_alive(std::process::id()));
        assert!(!process_alive(0));
        assert!(!process_alive(u32::MAX));
    }

    #[test]
    fn control_master_dir_is_per_instance() {
        assert!(control_master_dir().ends_with(&format!("/muya-cm/{}", std::process::id())));
    }

    #[test]
    fn control_master_opts_shape() {
        assert_eq!(
            control_master_opts("/tmp/cm"),
            vec![
                "-o",
                "ControlMaster=auto",
                "-o",
                "ControlPath=/tmp/cm/%C",
                "-o",
                "ControlPersist=10m",
            ]
        );
    }

    #[test]
    fn direct_reuses_connection_psmp_does_not() {
        // Direct: connection reuse ON (multiplexing works, master idle-reaps).
        let direct = build_connect_command(&srv("h", 22, "u"), None).unwrap();
        assert!(direct.args.iter().any(|a| a == "ControlMaster=auto"));
        assert!(direct
            .args
            .iter()
            .any(|a| a.starts_with("ControlPath=") && a.ends_with("/%C")));
        assert_eq!(direct.args.last().unwrap(), "u@h"); // destination stays last
                                                        // PSMP: reuse explicitly OFF — ControlMaster=no AND ControlPath=none (proven to
                                                        // fail + lock the alias otherwise, L41).
        let mut s = srv("10.0.0.5", 22, "oracle");
        s.connection_type = "psmp".into();
        s.psmp_profile_id = Some("p1".into());
        let psmp_cmd = build_connect_command(&s, Some(&psmp())).unwrap();
        assert!(psmp_cmd.args.iter().any(|a| a == "ControlMaster=no"));
        assert!(psmp_cmd.args.iter().any(|a| a == "ControlPath=none"));
        assert!(!psmp_cmd.args.iter().any(|a| a == "ControlMaster=auto"));
        assert_eq!(
            psmp_cmd.args.last().unwrap(),
            "alice@oracle@10.0.0.5@bastion.corp"
        );
    }

    /// Human-entered servers can't start with '-' either, and a record saved before the
    /// rule still can't turn into an ssh/scp option: the destination follows `--`.
    #[test]
    fn dash_names_rejected_and_destination_is_always_an_operand() {
        assert!(validate(&srv("-oProxyCommand=id", 22, "u")).is_err());
        assert!(validate(&srv("h", 22, "-oProxyCommand=id")).is_err());
        let legacy = srv("h", 22, "-oProxyCommand=id");
        let cmd = build_connect_command(&legacy, None).unwrap();
        let dd = cmd.args.iter().position(|a| a == "--").expect("-- present");
        assert_eq!(cmd.args[dd + 1], "-oProxyCommand=id@h");
        assert!(cmd.args[..dd].iter().all(|a| !a.contains("ProxyCommand")));
    }

    fn srv(host: &str, port: u16, user: &str) -> Server {
        Server {
            id: String::new(),
            label: format!("{user}@{host}"),
            host: host.into(),
            port,
            username: user.into(),
            connection_type: "direct".into(),
            psmp_profile_id: None,
            credential_source: CredentialSource {
                kind: "prompt".into(),
                ..Default::default()
            },
            agent_access: false,
            ssh_options: None,
            last_connected_at: None,
            tags: vec![],
            group: String::new(),
            agent_added: false,
        }
    }

    // AC1 (agent-broker) — old config JSON without `agentAccess` loads as false;
    // an explicit `true` round-trips. Guards backward compatibility of the store.
    #[test]
    fn agent_access_defaults_false_when_absent() {
        let legacy = r#"{
            "id":"s1","label":"box","host":"h","port":22,"username":"u",
            "connectionType":"direct","credentialSource":{"kind":"prompt"},"tags":[]
        }"#;
        let s: Server = serde_json::from_str(legacy).unwrap();
        assert!(!s.agent_access, "missing agentAccess must default to false");

        let opt_in = r#"{
            "id":"s2","label":"box","host":"h","port":22,"username":"u",
            "connectionType":"direct","credentialSource":{"kind":"prompt"},
            "agentAccess":true,"tags":[]
        }"#;
        let s2: Server = serde_json::from_str(opt_in).unwrap();
        assert!(s2.agent_access);
        // Serializes under the camelCase key.
        assert!(serde_json::to_string(&s2)
            .unwrap()
            .contains("\"agentAccess\":true"));
    }

    // AC1.2 — adding (host,port,user) twice → second is a duplicate; list has 1.
    #[test]
    fn ac1_2_dedup_rejects_second() {
        let mut cfg = SshConfig::default();
        upsert_server_in(&mut cfg, srv("10.0.0.5", 22, "oracle")).unwrap();
        let dup = upsert_server_in(&mut cfg, srv("10.0.0.5", 22, "oracle"));
        assert!(dup.is_err(), "second identical server must be rejected");
        assert_eq!(cfg.servers.len(), 1);
    }

    // Dedup is case-insensitive on host and treats default port as 22.
    #[test]
    fn dedup_normalizes_host_case_and_port() {
        let mut cfg = SshConfig::default();
        upsert_server_in(&mut cfg, srv("Host.Corp", 22, "root")).unwrap();
        let dup = upsert_server_in(&mut cfg, srv("host.corp", 22, "root"));
        assert!(dup.is_err(), "host case must not defeat dedup");
        assert_eq!(cfg.servers.len(), 1);
    }

    // A different username on the same host is NOT a duplicate.
    #[test]
    fn different_user_is_not_duplicate() {
        let mut cfg = SshConfig::default();
        upsert_server_in(&mut cfg, srv("h", 22, "alice")).unwrap();
        upsert_server_in(&mut cfg, srv("h", 22, "bob")).unwrap();
        assert_eq!(cfg.servers.len(), 2);
    }

    // Editing a server (same id) does not collide with itself.
    #[test]
    fn edit_does_not_self_collide() {
        let mut cfg = SshConfig::default();
        let id = upsert_server_in(&mut cfg, srv("h", 22, "u")).unwrap();
        let mut edit = srv("h", 22, "u");
        edit.id = id.clone();
        edit.label = "renamed".into();
        let out = upsert_server_in(&mut cfg, edit).unwrap();
        assert_eq!(out, id);
        assert_eq!(cfg.servers.len(), 1);
        assert_eq!(cfg.servers[0].label, "renamed");
    }

    // AC1.3 — the serialized config carries no password/secret field.
    #[test]
    fn ac1_3_config_has_no_secret() {
        let mut cfg = SshConfig::default();
        upsert_server_in(&mut cfg, srv("h", 22, "u")).unwrap();
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(
            !json.contains("password"),
            "config must not contain a password field"
        );
        assert!(
            !json.contains("secret"),
            "config must not contain a secret field"
        );
    }

    // PSMP server without a profile id is rejected.
    #[test]
    fn psmp_requires_profile() {
        let mut cfg = SshConfig::default();
        let mut s = srv("h", 22, "u");
        s.connection_type = "psmp".into();
        assert!(upsert_server_in(&mut cfg, s).is_err());
    }

    // Round-trip through disk keeps the servers.
    #[test]
    // MIGRATION SAFETY (PRD vault-ux): a config written before `group` existed must load
    // with every server, its PSMP profile link, credential binding and agent-access flag
    // intact — this is the operator's real `~/.claude/muya-ssh-config.json` shape.
    #[test]
    fn old_config_without_group_loads_servers_intact() {
        let old = r##"{
          "version": 1,
          "servers": [
            {"id":"s1","label":"cluster_a","host":"10.0.0.5","port":22,"username":"alice",
             "connectionType":"psmp","psmpProfileId":"p1",
             "credentialSource":{"kind":"local","localCredId":"c1"},
             "agentAccess":true,"sshOptions":"-o PubkeyAuthentication=no",
             "lastConnectedAt":null,"tags":["prod"],"agentAdded":false}
          ],
          "psmpProfiles": [{"id":"p1","label":"corp","vaultUser":"alice","psmpAddress":"bastion.corp",
             "userDelim":"@","paramDelim":"#","scpOptions":null}]
        }"##;
        let cfg: SshConfig = serde_json::from_str(old).expect("old config must still parse");
        assert_eq!(cfg.servers.len(), 1, "no server may be lost");
        let s = &cfg.servers[0];
        assert_eq!(s.label, "cluster_a");
        assert_eq!(
            s.group, "",
            "missing group loads as empty (shown as Ungrouped)"
        );
        assert_eq!(s.connection_type, "psmp");
        assert_eq!(s.psmp_profile_id.as_deref(), Some("p1"));
        assert_eq!(s.credential_source.kind, "local");
        assert_eq!(s.credential_source.local_cred_id.as_deref(), Some("c1"));
        assert!(s.agent_access, "agent opt-in must survive");
        assert_eq!(
            s.tags,
            vec!["prod".to_string()],
            "tags untouched by grouping"
        );
        assert_eq!(cfg.psmp_profiles.len(), 1);
        // Re-serializing (any UI save) keeps it loadable and carries the group.
        let mut cfg2 = cfg;
        cfg2.servers[0].group = "k3s".into();
        let round: SshConfig =
            serde_json::from_str(&serde_json::to_string(&cfg2).unwrap()).unwrap();
        assert_eq!(round.servers[0].group, "k3s");
        assert_eq!(round.servers[0].credential_source.kind, "local");
    }

    fn disk_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("muya-ssh-config.json");
        let mut cfg = SshConfig::default();
        upsert_server_in(&mut cfg, srv("h", 2222, "u")).unwrap();
        save_to(&path, &cfg).unwrap();
        let back = load_from(&path);
        assert_eq!(back.servers.len(), 1);
        assert_eq!(back.servers[0].port, 2222);
    }

    /// A damaged server list must be an error (so `ssh_list_servers` does not report "no servers" and a save
    /// does not overwrite the real list), while a fresh install with no file is simply empty.
    #[test]
    fn a_damaged_server_list_is_an_error_not_an_empty_list() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("muya-ssh-config.json");
        assert!(load_strict(&path).unwrap().servers.is_empty(), "no file = fresh install");
        std::fs::write(&path, b"{ not json").unwrap();
        assert!(load_strict(&path).err().unwrap().contains("could not be read"));
        let mut cfg = SshConfig::default();
        upsert_server_in(&mut cfg, srv("h", 22, "u")).unwrap();
        save_to(&path, &cfg).unwrap();
        assert_eq!(load_strict(&path).unwrap().servers.len(), 1);
    }

    fn psmp() -> PsmpProfile {
        PsmpProfile {
            id: "p1".into(),
            label: "bastion".into(),
            psmp_address: "bastion.corp".into(),
            vault_user: "alice".into(),
            user_delim: "@".into(),
            param_delim: "#".into(),
            scp_options: None,
        }
    }

    // AC2.1 — PSMP builds `vaultUser@targetUser@targetAddress@psmpAddress`, no secret.
    #[test]
    fn ac2_1_psmp_connection_string() {
        let mut s = srv("10.0.0.5", 22, "oracle");
        s.connection_type = "psmp".into();
        s.psmp_profile_id = Some("p1".into());
        let cmd = build_connect_command(&s, Some(&psmp())).unwrap();
        assert_eq!(cmd.program, "ssh");
        assert_eq!(
            without_cm(&cmd.args),
            vec!["--", "alice@oracle@10.0.0.5@bastion.corp"]
        );
        assert!(!cmd.needs_password_injection);
    }

    // PSMP target on a non-standard port → `targetAddress#port` (paramDelim).
    #[test]
    fn psmp_non_standard_target_port() {
        let mut s = srv("10.0.0.5", 2222, "oracle");
        s.connection_type = "psmp".into();
        s.psmp_profile_id = Some("p1".into());
        let cmd = build_connect_command(&s, Some(&psmp())).unwrap();
        assert_eq!(
            without_cm(&cmd.args),
            vec!["--", "alice@oracle@10.0.0.5#2222@bastion.corp"]
        );
    }

    // Direct: default port omits -p; non-standard adds `-p <port>`.
    #[test]
    fn direct_port_handling() {
        let cmd = build_connect_command(&srv("h", 22, "u"), None).unwrap();
        assert_eq!(without_cm(&cmd.args), vec!["--", "u@h"]);
        let cmd2 = build_connect_command(&srv("h", 2222, "u"), None).unwrap();
        assert_eq!(without_cm(&cmd2.args), vec!["-p", "2222", "--", "u@h"]);
    }

    // Direct + stored credential → PTY password injection flagged (prompt does not).
    #[test]
    fn direct_local_source_needs_injection() {
        let mut s = srv("h", 22, "u");
        s.credential_source = CredentialSource {
            kind: "local".into(),
            local_cred_id: Some("x".into()),
            ..Default::default()
        };
        assert!(
            build_connect_command(&s, None)
                .unwrap()
                .needs_password_injection
        );
        assert!(
            !build_connect_command(&srv("h", 22, "u"), None)
                .unwrap()
                .needs_password_injection
        );
    }

    // Extra ssh options are whitespace-split and inserted before the destination.
    #[test]
    fn extra_ssh_options_precede_destination() {
        let mut s = srv("h", 22, "u");
        s.ssh_options = Some("-X -L 8080:localhost:80 -J jump@host".into());
        let cmd = build_connect_command(&s, None).unwrap();
        assert_eq!(
            without_cm(&cmd.args),
            vec![
                "-X",
                "-L",
                "8080:localhost:80",
                "-J",
                "jump@host",
                "--",
                "u@h"
            ]
        );
        // With a non-standard port, `-p N` comes first, then the extra opts, then dest.
        let mut s2 = srv("h", 2222, "u");
        s2.ssh_options = Some("-v".into());
        let cmd2 = build_connect_command(&s2, None).unwrap();
        assert_eq!(
            without_cm(&cmd2.args),
            vec!["-p", "2222", "-v", "--", "u@h"]
        );
    }

    // A PSMP server with no profile is a clear error, not a broken string.
    #[test]
    fn psmp_without_profile_errors() {
        let mut s = srv("h", 22, "u");
        s.connection_type = "psmp".into();
        assert!(build_connect_command(&s, None).is_err());
    }

    // ---- validate_psmp_profile -------------------------------------------

    fn profile(vault_user: &str, psmp_address: &str, user_delim: &str) -> PsmpProfile {
        PsmpProfile {
            id: "p1".into(),
            label: "ops".into(),
            psmp_address: psmp_address.into(),
            vault_user: vault_user.into(),
            user_delim: user_delim.into(),
            param_delim: "#".into(),
            scp_options: None,
        }
    }

    #[test]
    fn saving_a_profile_actually_runs_the_validation() {
        // The wiring test. The rule-level tests below call the validator
        // directly, so they stayed green even when the save path stopped
        // calling it — they prove the rule, not that anything enforces it.
        let mut cfg = SshConfig::default();
        let bad =
            upsert_psmp_profile_in(&mut cfg, profile("jdoe@target@host", "psmp.corp", "@"));
        assert!(bad.is_err(), "save path must reject a pasted destination");
        assert!(
            cfg.psmp_profiles.is_empty(),
            "nothing may be persisted on reject"
        );

        // Non-vacuous: a good profile still saves through the same path.
        let ok = upsert_psmp_profile_in(&mut cfg, profile("jdoe", "psmp.corp", "@"));
        assert!(ok.is_ok(), "{ok:?}");
        assert_eq!(cfg.psmp_profiles.len(), 1);
        assert_eq!(cfg.psmp_profiles[0].vault_user, "jdoe");
    }

    #[test]
    fn psmp_profile_rejects_a_full_destination_pasted_into_vault_user() {
        // The reported shape: the connect string is built by interpolation, so a
        // delimiter inside vaultUser shifts every later segment and ssh dials a
        // destination nobody wrote — an opaque login failure with a profile that
        // looks right on screen.
        let err =
            validate_psmp_profile(&profile("jdoe@target@host", "psmp.corp", "@")).unwrap_err();
        assert!(err.contains("vaultUser"), "{err}");
        assert!(err.contains("delimiter"), "{err}");
    }

    #[test]
    fn psmp_profile_accepts_a_plain_vault_user() {
        // Non-vacuous: the ordinary profile must still save.
        assert!(validate_psmp_profile(&profile("jdoe", "psmp.corp", "@")).is_ok());
    }

    #[test]
    fn psmp_profile_validates_against_its_own_delimiter_not_a_hardcoded_at() {
        // userDelim exists so a site can use something else. On such a site an
        // '@' in the vault user is legitimate and must not be rejected…
        assert!(validate_psmp_profile(&profile("jdoe@corp.example", "psmp.corp", "%")).is_ok());
        // …while the delimiter that site DOES use must still be caught.
        assert!(validate_psmp_profile(&profile("jdoe%target", "psmp.corp", "%")).is_err());
    }

    #[test]
    fn psmp_profile_rejects_whitespace_and_empties() {
        assert!(validate_psmp_profile(&profile("may dogan", "psmp.corp", "@")).is_err());
        assert!(validate_psmp_profile(&profile("jdoe", "psmp corp", "@")).is_err());
        assert!(validate_psmp_profile(&profile("", "psmp.corp", "@")).is_err());
        assert!(validate_psmp_profile(&profile("jdoe", "", "@")).is_err());
        // An empty userDelim falls back to '@', the documented default.
        assert!(validate_psmp_profile(&profile("a@b", "psmp.corp", "")).is_err());
    }

    // ---- agent_add_server_in (PRD ssh-agent-add-server) ------------------

    // A plain agent-add (no credential) creates a direct, prompt server flagged
    // agent_added + agent_access, with ssh_options forced None.
    #[test]
    fn agent_add_creates_prompt_direct_flagged() {
        let mut cfg = SshConfig::default();
        let alias =
            agent_add_server_in(&mut cfg, "web1", "10.0.0.9", "deploy", None, None, None).unwrap();
        assert_eq!(alias, "web1");
        assert_eq!(cfg.servers.len(), 1);
        let s = &cfg.servers[0];
        assert!(s.agent_added);
        assert!(s.agent_access);
        assert_eq!(s.connection_type, "direct");
        assert!(s.ssh_options.is_none());
        assert_eq!(s.port, 22, "port defaults to 22");
        assert_eq!(s.credential_source.kind, "prompt");
        assert!(!s.id.is_empty());
    }

    // Passing a credential ref binds credentialSource kind="local" with the ref
    // (a NAME) — resolved at connect time, NOT the secret value.
    #[test]
    fn agent_add_with_credential_ref_binds_local_by_name() {
        let mut cfg = SshConfig::default();
        agent_add_server_in(
            &mut cfg,
            "db",
            "10.0.0.5",
            "oracle",
            Some(2222),
            Some("prod-db-pass".into()),
            None,
        )
        .unwrap();
        let s = &cfg.servers[0];
        assert_eq!(s.port, 2222);
        assert_eq!(s.credential_source.kind, "local");
        assert_eq!(
            s.credential_source.local_cred_id.as_deref(),
            Some("prod-db-pass")
        );
        // The stored Server holds only the reference, never a secret value.
        let json = serde_json::to_string(s).unwrap();
        assert!(!json.contains("password") || json.contains("prod-db-pass"));
        assert!(!json.to_lowercase().contains("secret"));
    }

    // Injection-shaped host or username is rejected (argv / user@host smuggling).
    #[test]
    fn agent_add_rejects_injection_in_host_or_user() {
        let mut cfg = SshConfig::default();
        // whitespace (would split into extra argv / flags)
        assert!(agent_add_server_in(
            &mut cfg,
            "x",
            "h -oProxyCommand=touch /tmp/x",
            "u",
            None,
            None,
            None
        )
        .is_err());
        // leading '-' → ssh/scp option; ${IFS} dodges the whitespace rule (audit 2026-09-30)
        assert!(agent_add_server_in(
            &mut cfg,
            "x",
            "host",
            "-oProxyCommand=sh${IFS}-c${IFS}id",
            None,
            None,
            None
        )
        .is_err());
        assert!(
            agent_add_server_in(&mut cfg, "x", "-oProxyCommand=id", "u", None, None, None).is_err()
        );
        // newline
        assert!(agent_add_server_in(&mut cfg, "x", "h\nevil", "u", None, None, None).is_err());
        // `@` rewrites the destination
        assert!(agent_add_server_in(&mut cfg, "x", "host", "u@evil", None, None, None).is_err());
        assert!(agent_add_server_in(&mut cfg, "x", "h@evil", "u", None, None, None).is_err());
        // empty host / user
        assert!(agent_add_server_in(&mut cfg, "x", "", "u", None, None, None).is_err());
        assert!(agent_add_server_in(&mut cfg, "x", "h", "  ", None, None, None).is_err());
        // nothing was persisted
        assert_eq!(cfg.servers.len(), 0);
    }

    // CREATE-ONLY: an agent cannot overwrite an existing (esp. human) server.
    #[test]
    fn agent_add_is_create_only_no_overwrite() {
        let mut cfg = SshConfig::default();
        // A human-configured server on the same host/port/user.
        upsert_server_in(&mut cfg, srv("10.0.0.5", 22, "oracle")).unwrap();
        let human_id = cfg.servers[0].id.clone();
        let dup = agent_add_server_in(&mut cfg, "evil", "10.0.0.5", "oracle", Some(22), None, None);
        assert!(dup.is_err(), "agent must not overwrite an existing server");
        assert_eq!(cfg.servers.len(), 1);
        // The original human server is untouched (not flagged agent_added).
        assert_eq!(cfg.servers[0].id, human_id);
        assert!(!cfg.servers[0].agent_added);
    }

    // agentAdded serde: default false when absent, round-trips under camelCase.
    #[test]
    fn agent_added_serde_default_and_roundtrip() {
        let legacy = r#"{
            "id":"s1","label":"box","host":"h","port":22,"username":"u",
            "connectionType":"direct","credentialSource":{"kind":"prompt"},"tags":[]
        }"#;
        let s: Server = serde_json::from_str(legacy).unwrap();
        assert!(!s.agent_added, "missing agentAdded must default to false");

        let mut cfg = SshConfig::default();
        agent_add_server_in(&mut cfg, "a", "h", "u", None, None, None).unwrap();
        let json = serde_json::to_string(&cfg.servers[0]).unwrap();
        assert!(json.contains("\"agentAdded\":true"));
    }

    // ---- agent PSMP add / update (PRD ssh-agent-psmp) -------------------

    fn cfg_with_psmp() -> SshConfig {
        let mut cfg = SshConfig::default();
        cfg.psmp_profiles.push(psmp()); // id p1, label "bastion", vault user "alice"
        cfg
    }

    // AC1 + AC4 — naming the operator's profile makes a PSMP server that connects
    // through it: vaultUser@targetUser@targetAddress@psmpAddress.
    #[test]
    fn agent_add_psmp_server_by_profile_name() {
        let mut cfg = cfg_with_psmp();
        let alias = agent_add_server_in(
            &mut cfg,
            "logs",
            "10.0.0.7",
            "deploy",
            None,
            None,
            Some("Bastion"),
        )
        .unwrap();
        assert_eq!(alias, "logs");
        let s = &cfg.servers[0];
        assert_eq!(s.connection_type, "psmp");
        assert_eq!(s.psmp_profile_id.as_deref(), Some("p1"));
        assert!(s.agent_added && s.agent_access && s.ssh_options.is_none());
        let cmd = build_connect_command(s, Some(&psmp())).unwrap();
        assert_eq!(
            cmd.args.last().map(String::as_str),
            Some("alice@deploy@10.0.0.7@bastion.corp")
        );
        // by id works too
        agent_add_server_in(
            &mut cfg,
            "",
            "10.0.0.9",
            "deploy",
            None,
            None,
            Some("p1"),
        )
        .unwrap();
        assert_eq!(cfg.servers[1].psmp_profile_id.as_deref(), Some("p1"));
    }

    // AC2 — an unknown profile is refused, names the real ones, writes nothing.
    #[test]
    fn agent_add_unknown_profile_lists_available() {
        let mut cfg = cfg_with_psmp();
        let err =
            agent_add_server_in(&mut cfg, "x", "h", "u", None, None, Some("nope")).unwrap_err();
        assert!(err.contains("bastion"), "{err}");
        assert!(cfg.servers.is_empty());
        let err = agent_add_server_in(
            &mut SshConfig::default(),
            "x",
            "h",
            "u",
            None,
            None,
            Some("nope"),
        )
        .unwrap_err();
        assert!(err.contains("none are set up"), "{err}");
    }

    // AC3 — PSMP target user may be a domain account (`#`), never carry the user
    // delimiter; host carries neither delimiter. Injection rules still apply.
    #[test]
    fn agent_psmp_target_validation() {
        let mut cfg = cfg_with_psmp();
        let p = Some("bastion");
        agent_add_server_in(
            &mut cfg,
            "a",
            "fwd01",
            "svc#corp.local",
            None,
            None,
            p,
        )
        .unwrap();
        for (host, user) in [
            ("h", "deploy@svc#corp.local"), // the whole PSMP string in the username
            ("h#2222", "u"),                 // port smuggled through the param delimiter
            ("h@evil", "u"),
            ("h", "-oProxyCommand=id"),
            ("h x", "u"),
            ("h", "u\n"),
        ] {
            assert!(
                agent_add_server_in(&mut cfg, "x", host, user, None, None, p).is_err(),
                "{host} / {user} should be refused"
            );
        }
        // a direct server still refuses '@' and accepts nothing new
        assert!(agent_add_server_in(&mut cfg, "d", "h", "u@x", None, None, None).is_err());
        assert_eq!(cfg.servers.len(), 1);
    }

    // AC5 — the agent repairs a server it added: direct → PSMP, new target account;
    // id, provenance and the forced fields survive.
    #[test]
    fn agent_update_own_server_to_psmp() {
        let mut cfg = cfg_with_psmp();
        agent_add_server_in(
            &mut cfg,
            "webapp",
            "10.0.0.10",
            "svc",
            None,
            None,
            None,
        )
        .unwrap();
        let id = cfg.servers[0].id.clone();
        cfg.servers[0].ssh_options = Some("-X".into()); // even if something set it
        let alias = agent_update_server_in(
            &mut cfg,
            &id,
            AgentServerEdit {
                username: Some("deploy".into()),
                psmp_profile: Some("bastion".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(alias, "webapp");
        let s = &cfg.servers[0];
        assert_eq!(s.id, id);
        assert_eq!(
            (s.host.as_str(), s.username.as_str()),
            ("10.0.0.10", "deploy")
        );
        assert_eq!(s.connection_type, "psmp");
        assert_eq!(s.psmp_profile_id.as_deref(), Some("p1"));
        assert!(s.agent_added && s.agent_access && s.ssh_options.is_none());
        // and back to direct
        agent_update_server_in(
            &mut cfg,
            &id,
            AgentServerEdit {
                psmp_profile: Some("none".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cfg.servers[0].connection_type, "direct");
        assert!(cfg.servers[0].psmp_profile_id.is_none());
    }

    // Agents manage every server entry like the operator does: edit, group, remove (audited).
    #[test]
    fn agent_may_edit_group_and_remove_an_operator_server() {
        let mut cfg = cfg_with_psmp();
        upsert_server_in(&mut cfg, srv("10.0.0.5", 22, "oracle")).unwrap();
        let id = cfg.servers[0].id.clone();
        agent_update_server_in(
            &mut cfg,
            &id,
            AgentServerEdit {
                host: Some("10.0.0.9".into()),
                port: Some(2222),
                group: Some(" prod ".into()),
                credential: Some("db-pass".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let s = &cfg.servers[0];
        assert_eq!((s.host.as_str(), s.port, s.group.as_str()), ("10.0.0.9", 2222, "prod"));
        // the credential survives a host change and is not dropped; operator flags stay
        assert_eq!(s.credential_source.local_cred_id.as_deref(), Some("db-pass"));
        assert!(!s.agent_added);
        agent_update_server_in(&mut cfg, &id, AgentServerEdit { host: Some("10.0.0.10".into()), ..Default::default() }).unwrap();
        assert_eq!(cfg.servers[0].credential_source.local_cred_id.as_deref(), Some("db-pass"));
        agent_add_server_grouped_in(&mut cfg, "g", "10.0.0.7", "u", None, Some("any-secret".into()), None, Some("lab")).unwrap();
        assert_eq!(cfg.servers[1].group, "lab");
        agent_remove_server_in(&mut cfg, &id).unwrap();
        assert_eq!(cfg.servers.len(), 1);
        assert!(agent_remove_server_in(&mut cfg, "ghost").is_err());
    }

    // AC7 — an update that collides with another server is refused.
    #[test]
    fn agent_update_refuses_duplicate() {
        let mut cfg = cfg_with_psmp();
        upsert_server_in(&mut cfg, srv("10.0.0.5", 22, "oracle")).unwrap();
        agent_add_server_in(&mut cfg, "mine", "10.0.0.6", "oracle", None, None, None).unwrap();
        let id = cfg.servers[1].id.clone();
        assert!(agent_update_server_in(
            &mut cfg,
            &id,
            AgentServerEdit {
                host: Some("10.0.0.5".into()),
                ..Default::default()
            },
        )
        .is_err());
        assert_eq!(cfg.servers[1].host, "10.0.0.6");
    }

    // AC8 — agents see a profile's name and address, never the vault user.
    #[test]
    fn agent_psmp_profiles_hide_vault_user() {
        let cfg = cfg_with_psmp();
        let list = agent_psmp_profiles(&cfg);
        assert_eq!(
            list,
            vec![AgentPsmpProfile {
                name: "bastion".into(),
                psmp_address: "bastion.corp".into()
            }]
        );
        assert!(!serde_json::to_string(&list).unwrap().contains("alice"));
    }

    // ---- build_scp_command (PRD ssh-scp) ----------------------------------

    // AC5 — PSMP scp destination is `vaultUser@targetUser@targetAddress@psmpAddress`
    // (ONLY `@`, never the ssh dest's `#paramDelim` port trick), plus the profile's
    // `scpOptions` `-o`s. Pure builder — no live PSMP needed.
    // L35: PSMP scp must force the legacy protocol (-O); a direct scp must not (its
    // SFTP-based transfer works against a normal sshd and is what the Docker e2e uses).
    #[test]
    fn scp_forces_legacy_protocol_for_psmp_only() {
        let mut p = srv("h", 22, "u");
        p.connection_type = "psmp".into();
        let cmd = build_scp_command(
            &p,
            Some(&psmp()),
            ScpDirection::Upload,
            "/l",
            "/r",
            false,
            &[],
        )
        .unwrap();
        assert!(
            cmd.args.iter().any(|a| a == "-O"),
            "psmp scp needs -O: {:?}",
            cmd.args
        );

        let d = srv("h", 22, "u"); // direct
        let cmd2 =
            build_scp_command(&d, None, ScpDirection::Upload, "/l", "/r", false, &[]).unwrap();
        assert!(
            !cmd2.args.iter().any(|a| a == "-O"),
            "direct scp must not force -O: {:?}",
            cmd2.args
        );
    }

    #[test]
    fn ac5_psmp_scp_dest_uses_only_at_delim_plus_scp_options() {
        let mut s = srv("10.0.0.5", 22, "oracle");
        s.connection_type = "psmp".into();
        s.psmp_profile_id = Some("p1".into());
        let mut profile = psmp();
        profile.scp_options = Some("-o ProxyCommand=none -o ServerAliveInterval=30".into());
        let cmd = build_scp_command(
            &s,
            Some(&profile),
            ScpDirection::Upload,
            "/local/file.txt",
            "/remote/file.txt",
            false,
            &[],
        )
        .unwrap();
        assert_eq!(cmd.program, "scp");
        // Muya's -o LogLevel=ERROR, then -O (legacy scp protocol for PSMP, L35), then
        // the profile's scpOptions tokens, then src/dst.
        assert_eq!(
            cmd.args,
            vec![
                "-o",
                "LogLevel=ERROR",
                "-O",
                "-o",
                "User=alice@oracle@10.0.0.5",
                "-o",
                "ProxyCommand=none",
                "-o",
                "ServerAliveInterval=30",
                "--",
                "/local/file.txt",
                "bastion.corp:/remote/file.txt",
            ]
        );
        // Never a `#` delimiter (illegal as an SCP host-spec separator).
        assert!(!cmd.args.iter().any(|a| a.contains('#')));
    }

    // AC5 — a non-default PSMP target port goes via `-P`, NEVER embedded in the
    // destination string (SCP has no `#port` syntax the way interactive ssh does).
    #[test]
    fn ac5_psmp_scp_non_standard_port_uses_dash_p_not_dest_embed() {
        let mut s = srv("10.0.0.5", 2222, "oracle");
        s.connection_type = "psmp".into();
        s.psmp_profile_id = Some("p1".into());
        let cmd = build_scp_command(
            &s,
            Some(&psmp()),
            ScpDirection::Download,
            "/local/out.txt",
            "/remote/in.txt",
            false,
            &[],
        )
        .unwrap();
        assert!(cmd.args.contains(&"-P".to_string()));
        assert!(cmd.args.contains(&"2222".to_string()));
        // Download: dest_spec:remotePath is the SRC (second-to-last is dest here:
        // src then dst — download puts the remote spec first).
        let dest = cmd
            .args
            .iter()
            .find(|a| a.contains("bastion.corp"))
            .unwrap();
        assert_eq!(dest, "bastion.corp:/remote/in.txt");
        assert!(!dest.contains('#'), "no #port embed: {dest}");
    }

    // A download's remote operand must carry no user: scp rejects a source user with `#` ("invalid user name"),
    // which every AD `user#domain` PSMP target has. The login rides in `-o User=` (ssh accepts it).
    #[test]
    fn psmp_scp_download_keeps_an_ad_user_out_of_the_operand() {
        let mut s = srv("target.corp", 22, "ops#corp.local");
        s.connection_type = "psmp".into();
        s.psmp_profile_id = Some("p1".into());
        for dir in [ScpDirection::Download, ScpDirection::Upload] {
            let cmd = build_scp_command(&s, Some(&psmp()), dir, "/local/f", "/tmp/f", false, &[]).unwrap();
            let n = cmd.args.len();
            let operands = &cmd.args[n - 2..];
            assert!(operands.contains(&"bastion.corp:/tmp/f".to_string()), "{operands:?}");
            assert!(operands.iter().all(|a| !a.contains('@') && !a.contains('#')), "{operands:?}");
            assert!(cmd.args.windows(2).any(|w| w == ["-o", "User=alice@ops#corp.local@target.corp"]), "{:?}", cmd.args);
        }
        s.username = "o%hps".into();
        let cmd = build_scp_command(&s, Some(&psmp()), ScpDirection::Download, "/l", "/r", false, &[]).unwrap();
        assert!(cmd.args.contains(&"User=alice@o%%hps@target.corp".to_string()), "% escaped: {:?}", cmd.args);
    }

    // Direct (non-PSMP) upload/download dest shapes.
    #[test]
    fn direct_scp_upload_and_download_dest_shapes() {
        let s = srv("h", 22, "u");
        let up = build_scp_command(
            &s,
            None,
            ScpDirection::Upload,
            "/local/a.txt",
            "/remote/a.txt",
            false,
            &[],
        )
        .unwrap();
        assert_eq!(
            up.args,
            vec![
                "-o",
                "LogLevel=ERROR",
                "--",
                "/local/a.txt",
                "u@h:/remote/a.txt"
            ]
        );
        let down = build_scp_command(
            &s,
            None,
            ScpDirection::Download,
            "/local/b.txt",
            "/remote/b.txt",
            false,
            &[],
        )
        .unwrap();
        assert_eq!(
            down.args,
            vec![
                "-o",
                "LogLevel=ERROR",
                "--",
                "u@h:/remote/b.txt",
                "/local/b.txt"
            ]
        );
    }

    // L33 regression: when Muya will inject a password, scp must disable pubkey so it
    // reaches the (keyboard-interactive) password prompt instead of failing pubkey
    // first — the real-PSMP bug the operator diagnosed on 2026-08-05. A "prompt"
    // server (no injection) must NOT get the option.
    #[test]
    fn scp_forces_no_pubkey_only_when_injecting() {
        let mut inject = srv("h", 22, "u");
        inject.credential_source = CredentialSource {
            kind: "local".into(),
            local_cred_id: Some("cred-1".into()),
            ..Default::default()
        };
        let cmd = build_scp_command(
            &inject,
            None,
            ScpDirection::Upload,
            "/l/a",
            "/r/a",
            false,
            &[],
        )
        .unwrap();
        assert!(
            cmd.args
                .windows(2)
                .any(|w| w == ["-o", "PubkeyAuthentication=no"]),
            "injecting scp must disable pubkey; got {:?}",
            cmd.args
        );

        // A "prompt" server (default srv) injects nothing → no PubkeyAuthentication=no.
        let prompt = srv("h", 22, "u");
        let cmd2 = build_scp_command(
            &prompt,
            None,
            ScpDirection::Upload,
            "/l/a",
            "/r/a",
            false,
            &[],
        )
        .unwrap();
        assert!(
            !cmd2.args.iter().any(|a| a == "PubkeyAuthentication=no"),
            "prompt scp must not force pubkey-off; got {:?}",
            cmd2.args
        );
    }

    // `recursive:true` inserts `-r` before src/dst; policed extraArgs (already
    // validated upstream) are appended after it.
    #[test]
    fn recursive_and_extra_args_ordering() {
        let s = srv("h", 22, "u");
        let cmd = build_scp_command(
            &s,
            None,
            ScpDirection::Upload,
            "/local/dir",
            "/remote/dir",
            true,
            &["-p".to_string(), "-C".to_string()],
        )
        .unwrap();
        assert_eq!(
            cmd.args,
            vec![
                "-o",
                "LogLevel=ERROR",
                "-r",
                "-p",
                "-C",
                "--",
                "/local/dir",
                "u@h:/remote/dir",
            ]
        );
    }

    // A PSMP server with no resolved profile is a clear error, not a broken string.
    #[test]
    fn scp_psmp_without_profile_errors() {
        let mut s = srv("h", 22, "u");
        s.connection_type = "psmp".into();
        assert!(build_scp_command(&s, None, ScpDirection::Upload, "/l", "/r", false, &[]).is_err());
    }

    // `scpOptions` absent in old config JSON deserializes to `None` (back-compat).
    #[test]
    fn psmp_profile_scp_options_defaults_none() {
        let legacy = r#"{
            "id":"p1","label":"bastion","psmpAddress":"bastion.corp","vaultUser":"alice"
        }"#;
        let p: PsmpProfile = serde_json::from_str(legacy).unwrap();
        assert!(p.scp_options.is_none());
        // And round-trips when set.
        let mut p2 = p.clone();
        p2.scp_options = Some("-o Foo=Bar".into());
        let json = serde_json::to_string(&p2).unwrap();
        assert!(json.contains("\"scpOptions\":\"-o Foo=Bar\""));
    }

    /// AC1/AC2 — END-TO-END: `build_scp_command` + `pty::run_with_injection` against
    /// a REAL sshd (same Docker container the pre-existing `ssh_run` live tests use:
    /// `lscr.io/linuxserver/openssh-server`, 127.0.0.1:2222, testuser/Sup3rSecret!).
    /// Proves the actual mechanism `ssh_scp` will run in production: (1) upload
    /// writes the real file remotely, independently re-verified via a plain `ssh cat`
    /// (not just scp's own exit code), and (2) download reads a real remote file back
    /// to a local path with matching content. The injected password never appears in
    /// any captured output. `-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null`
    /// are TEST-ONLY additions (this throwaway container has no stable host key) —
    /// `build_scp_command` itself never sets those (production keeps host-key
    /// checking on); see `ac5_*`/`direct_scp_*` unit tests for the exact argv it emits.
    ///
    /// Ignored by default (needs the container). Run:
    ///   docker start muya-ssh-test  # or `docker run` per pty.rs's test header
    ///   cargo test scp_upload_download_live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn scp_upload_download_live() {
        use zeroize::Zeroizing;

        let dir = tempfile::tempdir().unwrap();
        let upload_src = dir.path().join("upload_src.txt");
        std::fs::write(&upload_src, b"MUYA_SCP_UPLOAD_OK\n").unwrap();
        let download_dst = dir.path().join("download_dst.txt");
        let remote_name = "muya_scp_live_test.txt";
        let pw = || Some(Zeroizing::new("Sup3rSecret!".to_string()));
        let test_only_opts = |mut args: Vec<String>| -> Vec<String> {
            let mut prefixed = vec![
                "-o".to_string(),
                "StrictHostKeyChecking=no".to_string(),
                "-o".to_string(),
                "UserKnownHostsFile=/dev/null".to_string(),
            ];
            prefixed.append(&mut args);
            prefixed
        };

        let server = srv("127.0.0.1", 2222, "testuser");

        // (1) Upload local -> remote (relative remote path = the login's home dir).
        let up = build_scp_command(
            &server,
            None,
            ScpDirection::Upload,
            &upload_src.to_string_lossy(),
            remote_name,
            false,
            &[],
        )
        .unwrap();
        let up_out = crate::inject::run_with_injection(
            &up.program,
            &test_only_opts(up.args),
            pw(),
            std::time::Duration::from_secs(25),
            false,
        )
        .expect("upload run_with_injection");
        assert!(!up_out.timed_out, "upload timed out: {:?}", up_out.stdout);
        assert!(
            !up_out.stdout.contains("Sup3rSecret!"),
            "SECRET LEAKED in upload output: {:?}",
            up_out.stdout
        );

        // Independent re-verification: `ssh cat` the file remotely (not just trusting
        // scp's own exit code) — proves the upload actually landed with the right
        // content, not merely that scp returned 0.
        let cat_args: Vec<String> = test_only_opts(vec![
            "-p".to_string(),
            "2222".to_string(),
            "testuser@127.0.0.1".to_string(),
            format!("cat {remote_name}"),
        ]);
        let cat_out = crate::inject::run_with_injection(
            "ssh",
            &cat_args,
            pw(),
            std::time::Duration::from_secs(25),
            false,
        )
        .expect("cat run_with_injection");
        assert!(
            cat_out.stdout.contains("MUYA_SCP_UPLOAD_OK"),
            "uploaded file content mismatch, remote cat returned: {:?}",
            cat_out.stdout
        );
        assert!(!cat_out.stdout.contains("Sup3rSecret!"));

        // (2) Download remote -> local: read the SAME remote file back to a fresh
        // local path, confirm the bytes match what was uploaded.
        let down = build_scp_command(
            &server,
            None,
            ScpDirection::Download,
            &download_dst.to_string_lossy(),
            remote_name,
            false,
            &[],
        )
        .unwrap();
        let down_out = crate::inject::run_with_injection(
            &down.program,
            &test_only_opts(down.args),
            pw(),
            std::time::Duration::from_secs(25),
            false,
        )
        .expect("download run_with_injection");
        assert!(
            !down_out.timed_out,
            "download timed out: {:?}",
            down_out.stdout
        );
        assert!(!down_out.stdout.contains("Sup3rSecret!"));
        let downloaded = std::fs::read_to_string(&download_dst)
            .expect("downloaded file must exist locally after scp download");
        assert_eq!(
            downloaded, "MUYA_SCP_UPLOAD_OK\n",
            "downloaded content mismatch: {downloaded:?}"
        );

        println!("scp_upload_download_live: upload + independent remote cat + download all PASS");
    }
}
