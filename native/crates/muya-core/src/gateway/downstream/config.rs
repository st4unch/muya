use std::{
    fs,
    io::{self, Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use muya_tool_catalog::CatalogEntry;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{Failure, Result};

pub const LIMIT: usize = 5 * 1024 * 1024;
pub const MAX_SERVERS: usize = 64;
pub const FILE: &str = "gateway-servers.json";
pub const VIEW: &str = ".claude/muya-gateway-tools.json";

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Definition {
    pub name: String,
    #[serde(flatten)]
    pub transport: Transport,
    #[serde(default)]
    pub env_refs: Vec<EnvRef>,
    #[serde(default)]
    pub sandbox: Sandbox,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_from: Option<super::clients::ClientSource>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Transport {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
    },
    Remote {
        url: String,
        #[serde(default)]
        auth: Auth,
    },
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(
    tag = "method",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Auth {
    #[default]
    None,
    Bearer {
        vault_ref: String,
    },
    Headers {
        headers: Vec<EnvRef>,
    },
    /// A credential carried in a URL query parameter (`param`), held in the
    /// vault and added to the outgoing request only.
    Query {
        param: String,
        vault_ref: String,
    },
    Basic {
        username_ref: String,
        password_ref: String,
    },
    OAuth {
        #[serde(default)]
        options: OAuthOptions,
    },
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OAuthOptions {
    pub pre_registered_ref: Option<String>,
    pub metadata_document: Option<String>,
    pub manual_client_ref: Option<String>,
    pub callback_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual: Option<ManualOAuthClient>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManualOAuthClient {
    pub issuer: String,
    pub client_id: String,
    pub client_secret_ref: Option<String>,
}

impl Auth {
    fn validate(&self) -> Result<()> {
        let reference = |s: &str| {
            if s.is_empty() || s.len() > 256 || s.chars().any(char::is_control) {
                return Err(Failure::bad("Refer to credentials by vault name."));
            }
            Ok(())
        };
        match self {
            Self::None => Ok(()),
            Self::OAuth { options } => {
                for name in [&options.pre_registered_ref, &options.manual_client_ref]
                    .into_iter()
                    .flatten()
                {
                    reference(name)?;
                }
                if let Some(document) = options.metadata_document.as_deref() {
                    let url = super::remote::endpoint(document)?;
                    if url.scheme() != "https" || url.path() == "/" {
                        return Err(Failure::bad(
                            "A client metadata document needs a public HTTPS URL with a path.",
                        ));
                    }
                }
                if let Some(manual) = options.manual.as_ref() {
                    super::remote::endpoint(&manual.issuer)?;
                    if manual.client_id.trim().is_empty()
                        || manual.client_id.len() > 4096
                        || manual.client_id.chars().any(char::is_control)
                    {
                        return Err(Failure::bad("Enter the OAuth client ID."));
                    }
                    if let Some(secret) = &manual.client_secret_ref {
                        reference(secret)?;
                    }
                }
                if options.callback_port.is_some_and(|port| port < 1024) {
                    return Err(Failure::bad(
                        "The OAuth callback port must be 1024 or higher.",
                    ));
                }
                Ok(())
            }
            Self::Bearer { vault_ref } => reference(vault_ref),
            Self::Query { param, vault_ref } => {
                if !super::remote::credential_param(param) {
                    return Err(Failure::bad("Choose a supported credential query parameter."));
                }
                reference(vault_ref)
            }
            Self::Basic {
                username_ref,
                password_ref,
            } => {
                reference(username_ref)?;
                reference(password_ref)
            }
            Self::Headers { headers } => {
                if !(1..=16).contains(&headers.len()) {
                    return Err(Failure::bad(
                        "Configure between one and sixteen credential headers.",
                    ));
                }
                let mut names = std::collections::HashSet::new();
                for header in headers {
                    if !names.insert(super::remote::custom_header(&header.name)?) {
                        return Err(Failure::bad("Use distinct credential header names."));
                    }
                    reference(&header.vault_ref)?;
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvRef {
    pub name: String,
    pub vault_ref: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sandbox {
    pub enabled: bool,
    #[serde(default)]
    pub paths: Vec<PathBuf>,
}

impl Default for Sandbox {
    fn default() -> Self {
        Self {
            enabled: true,
            paths: vec![],
        }
    }
}

impl Definition {
    pub fn auth_method(&self) -> &'static str {
        match &self.transport {
            Transport::Stdio { .. } if !self.env_refs.is_empty() => "vault_env",
            Transport::Remote {
                auth: Auth::Bearer { .. },
                ..
            } => "bearer",
            Transport::Remote {
                auth: Auth::Query { .. },
                ..
            } => "query",
            Transport::Remote {
                auth: Auth::Basic { .. },
                ..
            } => "basic",
            Transport::Remote {
                auth: Auth::Headers { .. },
                ..
            } => "headers",
            Transport::Remote {
                auth: Auth::OAuth { .. },
                ..
            } => "oauth",
            _ => "none",
        }
    }

    /// Every vault reference this definition reads.
    pub(super) fn vault_refs(&self) -> Vec<&str> {
        let mut refs: Vec<&str> = self.env_refs.iter().map(|r| r.vault_ref.as_str()).collect();
        if let Transport::Remote { auth, .. } = &self.transport {
            match auth {
                Auth::None | Auth::OAuth { .. } => {}
                Auth::Bearer { vault_ref } | Auth::Query { vault_ref, .. } => refs.push(vault_ref),
                Auth::Headers { headers } => {
                    refs.extend(headers.iter().map(|h| h.vault_ref.as_str()))
                }
                Auth::Basic { username_ref, password_ref } => {
                    refs.push(username_ref);
                    refs.push(password_ref);
                }
            }
        }
        refs
    }

    /// The vault names the definition refers to.
    pub(super) fn refs(&self) -> Vec<&str> {
        let mut refs: Vec<&str> = self.env_refs.iter().map(|e| e.vault_ref.as_str()).collect();
        if let Transport::Remote { auth, .. } = &self.transport {
            match auth {
                Auth::None => {}
                Auth::Bearer { vault_ref } | Auth::Query { vault_ref, .. } => refs.push(vault_ref),
                Auth::Basic { username_ref, password_ref } => refs.extend([username_ref.as_str(), password_ref]),
                Auth::Headers { headers } => refs.extend(headers.iter().map(|h| h.vault_ref.as_str())),
                Auth::OAuth { options } => {
                    refs.extend([&options.pre_registered_ref, &options.manual_client_ref].into_iter().flatten().map(String::as_str));
                    refs.extend(options.manual.as_ref().and_then(|m| m.client_secret_ref.as_deref()));
                }
            }
        }
        refs
    }

    pub(super) fn has_credentials(&self) -> bool {
        self.auth_method() != "none"
    }

    pub(super) fn unsandboxed(&self) -> bool {
        matches!(self.transport, Transport::Stdio { .. }) && !self.sandbox.enabled
    }

    pub fn fingerprint(&self) -> Result<String> {
        let name = &self.name;
        let valid_name = !name.is_empty()
            && name.len() <= 48
            && name != "muya"
            && name != "muya-call"
            && name.as_bytes()[0].is_ascii_alphanumeric()
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'));
        if !valid_name {
            return Err(Failure::bad(
                "Choose a unique server name using letters, numbers, underscores or hyphens.",
            ));
        }
        match &self.transport {
            Transport::Stdio { command, args } => {
                if command.is_empty()
                    || command.contains('\0')
                    || args.len() > 128
                    || args.iter().any(|a| a.len() > 4096 || a.contains('\0'))
                    || (command.contains('/') && !Path::new(command).is_absolute())
                {
                    return Err(Failure::bad(
                        "Enter a command name or an absolute executable path and valid arguments.",
                    ));
                }
            }
            Transport::Remote { url, auth } => {
                super::remote::remote_endpoint(url)?;
                auth.validate()?;
                if !self.env_refs.is_empty()
                    || !self.sandbox.paths.is_empty()
                    || !self.sandbox.enabled
                {
                    return Err(Failure::bad(
                        "Environment and sandbox settings apply to local servers.",
                    ));
                }
            }
        }
        let mut env = std::collections::HashSet::new();
        for item in &self.env_refs {
            if item.name.is_empty()
                || item.name.len() > 64
                || item.name.as_bytes()[0].is_ascii_digit()
                || !item
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || matches!(item.name.as_str(), "HOME" | "PATH" | "LANG" | "TMPDIR")
                || item.vault_ref.is_empty()
                || item.vault_ref.len() > 256
                || !env.insert(&item.name)
            {
                return Err(Failure::bad(
                    "Use distinct environment names and refer to secrets by vault name.",
                ));
            }
        }
        if self.env_refs.len() > 32
            || self.sandbox.paths.len() > 32
            || self.sandbox.paths.iter().any(|p| {
                !p.is_absolute() || p.to_str().is_none_or(|s| s.chars().any(char::is_control))
            })
        {
            return Err(Failure::bad("Sandbox paths must be absolute paths."));
        }
        let data =
            serde_json::to_vec(self).map_err(|_| Failure::bad("Invalid server definition."))?;
        if data.len() > 64 * 1024 {
            return Err(Failure::bad("Server definition is too large."));
        }
        Ok(digest(&data))
    }
}

pub fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub definition: Definition,
    pub consent: Consent,
    pub enabled: bool,
    /// Saved while the Password Store was locked. Check for pasted values before connecting or starting.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub check_vault_before_launch: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub client_relay: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub search_inside: bool,
    #[serde(default)]
    pub tools: Vec<CatalogEntry>,
    /// Set when an agent added this server through `mcp_add_server`. It lives here, not in the
    /// definition, so the consent hash of a server does not depend on who added it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by: Option<AddedBy>,
    /// The operator switched it off: no agent turns it on again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held_off: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AddedBy {
    pub session: String,
    pub at: String,
    /// When the operator approved the definition as it is now. `None` = pending: the server is disabled, never
    /// connects, resolves no credential and offers no tools until the operator approves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<String>,
    /// Where the remote host was when the agent added or last edited it: "this Mac", "internal network" or
    /// "internet". Stored then so building a row never resolves a name; shown to the operator beside Approve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    /// Id of the operator's standing rule that approved it (docs/prd-agent-reach.md 5.5). The rule itself is in the Password Store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// The Password Store entries the definition led to when it was approved. A name that leads elsewhere is not served.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bound_entries: Vec<BoundEntry>,
    /// Why it waits again, after it had been approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct BoundEntry {
    pub label: String,
    /// Empty: the name led nowhere at the approval.
    pub id: String,
}

impl AddedBy {
    /// What an approval gave is gone: the definition is judged anew.
    pub(super) fn withdraw(&mut self) {
        (self.approved_at, self.rule, self.reason) = (None, None, None);
        self.bound_entries.clear();
    }
}

impl Record {
    pub fn pending(&self) -> bool {
        self.added_by.as_ref().is_some_and(|a| a.approved_at.is_none())
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Consent {
    pub at: String,
    pub definition_hash: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Store {
    version: u32,
    pub servers: Vec<Record>,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            version: 1,
            servers: vec![],
        }
    }
}

pub fn load(path: &Path) -> io::Result<Store> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Store::default()),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT {
        return Err(io::Error::other("gateway configuration is too large"));
    }
    let mut state: Store = serde_json::from_slice(&bytes)?;
    // A record an agent added before approval existed (addedBy, no approvedAt) may be enabled with cached tools:
    // it is pending like any new one, so nothing of it is offered or started until the operator approves it.
    for record in state.servers.iter_mut().filter(|r| r.pending()) {
        record.enabled = false;
        record.tools.clear();
    }
    if state.version != 1
        || state.servers.len() > MAX_SERVERS
        || state.servers.iter().any(|record| {
            record.definition.fingerprint().ok().as_ref() != Some(&record.consent.definition_hash)
        })
    {
        return Err(io::Error::other(
            "gateway configuration or consent is invalid",
        ));
    }
    Ok(state)
}

pub fn save(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let data = serde_json::to_vec(value)?;
    if data.len() > LIMIT {
        return Err(io::Error::other("gateway store exceeds its size limit"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("gateway store has no parent"))?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    tmp.write_all(&data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
