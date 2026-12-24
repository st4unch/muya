//! Reads what Codex, opencode and Claude Code already hold about model providers (docs/prd-agent-model-providers.md
//! §7.8) and returns drafts for `background.config.save`. Read only: nothing is started, written or sent.
//!
//! No key, header value or token is ever copied into the answer: only names of variables, header names and fixed
//! sentences. No parser message is passed on, because it quotes the file.

use super::model_proxy::header_allowed;
use super::providers::{draft_check, normal_url};
use crate::gateway::downstream::remote::credential_param;
use crate::inventory::read::strip_jsonc;
use gateway_http::Url;
use serde_json::{json, Map, Value};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const MAX_FILE: u64 = 1 << 20;
const MAX_PROFILES: usize = 32;
const MAX_ENTRIES: usize = 64;
const MAX_MODELS: usize = 64;
const MAX_HEADERS: usize = 16;
const MAX_ENV_NAMES: usize = 64;
const MAX_NAME: usize = 64;
/// A shorter literal would match ordinary names and throw their drafts away.
const MIN_SECRET: usize = 8;

const NOT_KNOWN: &str = "Its format is not recognised.";
const NO_ADDRESS: &str = "It has no address.";
const HELPER: &str = "It signs in with a helper program.";
const PLAN: &str = "It uses a Claude plan sign-in. Claude plans work through Claude Code only.";
const HOLDS_KEY: &str = "It has a key where a name or an address belongs.";
const TOO_MANY: &str = "It has more than 64 providers.";

const KEY_STARTS: [&str; 17] = [
    "sk-", "sk_", "rk_", "ghp_", "gho_", "ghs_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "AKIA", "ASIA", "AIza", "hf_",
    "Bearer ", "Basic ", "-----BEGIN",
];

/// Ids Codex keeps for itself.
const CODEX_BUILT_IN: [&str; 6] = ["openai", "ollama", "lmstudio", "oss", "amazon-bedrock", "gcp"];
const CODEX_KEYS: [&str; 48] = [
    "model", "model_provider", "model_providers", "model_context_window", "model_reasoning_effort", "profile",
    "profiles", "approval_policy", "sandbox_mode", "sandbox_workspace_write", "projects", "mcp_servers", "features",
    "tui", "notice", "shell_environment_policy", "history", "otel", "web_search", "personality", "notify",
    "instructions", "file_opener", "hide_agent_reasoning", "check_for_update_on_startup",
    "cli_auth_credentials_store", "agents", "tools", "plugins", "marketplaces", "skills", "memories", "analytics",
    "feedback", "openai_base_url", "permissions", "hooks", "apps", "windows", "service_tier", "model_verbosity",
    "model_reasoning_summary", "review_model", "forced_login_method", "developer_instructions", "chatgpt_base_url",
    "mcp_oauth_credentials_store", "project_doc_max_bytes",
];
/// The top-level keys of opencode's published schema, both layouts.
const OPENCODE_KEYS: [&str; 56] = [
    "$schema", "shell", "model", "default_agent", "update", "share", "enterprise", "username", "timezone", "automations",
    "permissions", "policies", "agents", "snapshots", "watcher", "formatter", "lsp", "media", "tool_output", "mcp",
    "compaction", "skills", "commands", "instructions", "references", "websearch", "plugins", "worktree", "warming",
    "providers", "identities", "experimental", "logLevel", "server", "command", "reference", "snapshot", "plugin",
    "autoshare", "autoupdate", "disabled_providers", "enabled_providers", "small_model", "subagent_depth", "mode", "agent",
    "provider", "layout", "permission", "tools", "attachment", "theme", "keybinds", "tui", "autocompact", "small-model",
];
const CLAUDE_KEYS: [&str; 47] = [
    "$schema", "env", "permissions", "hooks", "model", "apiKeyHelper", "statusLine", "enabledPlugins",
    "extraKnownMarketplaces", "theme", "includeCoAuthoredBy", "cleanupPeriodDays", "outputStyle", "sandbox",
    "forceLoginMethod", "alwaysThinkingEnabled", "effortLevel", "skipDangerousModePermissionPrompt",
    "companyAnnouncements", "disableAllHooks", "enableAllProjectMcpServers", "enabledMcpjsonServers", "attribution",
    "language", "voiceEnabled", "tui", "agent", "respectGitignore", "spinnerTipsEnabled", "verbose", "awsAuthRefresh",
    "awsCredentialExport", "availableModels", "autoUpdatesChannel", "autoCompactEnabled", "autoMemoryEnabled",
    "editorMode", "preferredNotifChannel", "showThinkingSummaries", "disabledMcpjsonServers", "forceLoginOrgUUID",
    "voice", "worktree", "viewMode", "fastMode", "teammateMode", "claudeMdExcludes",
];

/// `background.config.import`: `env` is the login environment, the only source of folders (`HOME` among them).
pub fn import(env: &[(String, String)]) -> Value {
    let Some(home) = var(env, "HOME").map(PathBuf::from).filter(|h| h.is_absolute()) else {
        let none: Vec<Value> = ["codex", "opencode", "claude"].iter().map(|c| json!({"client": c, "result": "nothing found"})).collect();
        return json!({"clients": none, "drafts": [], "skipped": []});
    };
    let mut all = [codex(&home, env), opencode(&home, env), claude(&home, env)];
    // The last guard: whatever a file did with its values, none of them leaves in another field.
    let secrets: Vec<String> = all.iter().flat_map(|o| o.secrets.iter().cloned()).filter(|s| s.len() >= MIN_SECRET).collect();
    // Values only: a rejected word may be one of the field names Muya itself writes.
    let leaks = |v: &Value| any_text(v, &|text| text.contains("sk-ant-oat") || secrets.iter().any(|s| text.contains(s.as_str())));
    let (mut clients, mut drafts, mut skipped) = (vec![], vec![], vec![]);
    for out in &mut all {
        // "found": there is something to show. A file that configures no provider is "nothing found".
        let found = !out.drafts.is_empty() || out.skipped.iter().any(|(_, why)| *why != NOT_KNOWN);
        let result = if found { "found" } else if out.unknown { "format not recognised" } else { "nothing found" };
        clients.push(json!({"client": out.client, "result": result}));
        for draft in out.drafts.drain(..) {
            if leaks(&draft) {
                skipped.push(json!({"client": out.client, "name": "entry", "reason": HOLDS_KEY}));
            } else {
                drafts.push(draft);
            }
        }
        for (name, reason) in out.skipped.drain(..) {
            let name = if leaks(&json!(name)) { "entry".into() } else { name };
            skipped.push(json!({"client": out.client, "name": name, "reason": reason}));
        }
    }
    json!({"clients": clients, "drafts": drafts, "skipped": skipped})
}

fn any_text(v: &Value, found: &dyn Fn(&str) -> bool) -> bool {
    match v {
        Value::String(s) => found(s),
        Value::Array(all) => all.iter().any(|v| any_text(v, found)),
        Value::Object(map) => map.values().any(|v| any_text(v, found)),
        _ => false,
    }
}

/// What one client gave.
struct Out {
    client: &'static str,
    drafts: Vec<Value>,
    skipped: Vec<(String, &'static str)>,
    /// Literal secrets seen, only for the guard above.
    secrets: Vec<String>,
    unknown: bool,
    /// What the login environment has set, by name.
    set: Vec<String>,
}

/// A provider as a client's files describe it, before the rules of a record.
#[derive(Default)]
struct Entry {
    name: String,
    api: &'static str,
    address: String,
    auth: &'static str,
    headers: Vec<String>,
    models: Vec<Value>,
    env_names: Vec<String>,
    key_hint: Option<String>,
}

impl Out {
    fn new(client: &'static str, env: &[(String, String)]) -> Self {
        let set = env.iter().map(|(name, _)| name.clone()).collect();
        Self { client, drafts: vec![], skipped: vec![], secrets: vec![], unknown: false, set }
    }

    /// A name that may be shown and saved: one that reads like a variable for a secret, or one that is really set.
    fn usable(&self, n: &str) -> bool {
        env_name_form(n) && (secret_word_last(n) || self.set.iter().any(|s| s == n))
    }

    fn skip(&mut self, name: &str, reason: &'static str) {
        if self.skipped.len() < MAX_ENTRIES {
            self.skipped.push((shown(name), reason));
        }
    }

    fn secret(&mut self, value: &str) {
        self.secrets.push(value.trim().to_string());
    }

    /// What a file has where the name of a variable belongs: anything but such a name is taken for a secret.
    fn variable(&mut self, value: &str) {
        if !self.usable(value) {
            self.secret(value);
        }
    }

    /// A file that is there but was not taken is reported, never silently left out.
    fn file(&mut self, path: &Path, roots: &[PathBuf]) -> Option<String> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match read(path, roots) {
            Ok(text) => text,
            Err(reason) => {
                self.unknown |= reason == NOT_KNOWN;
                self.skip(&name, reason);
                None
            }
        }
    }

    fn unreadable_format(&mut self, path: &Path) {
        self.unknown = true;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.skip(&name, NOT_KNOWN);
    }

    /// The entry as a draft that `save` takes, or the reason why it is none.
    fn add(&mut self, e: Entry) {
        if self.drafts.len() >= MAX_ENTRIES {
            return;
        }
        if e.address.trim().is_empty() {
            return self.skip(&e.name, NO_ADDRESS);
        }
        let url = match address(&e.address) {
            Ok(url) => url,
            Err(reason) => return self.skip(&e.name, reason),
        };
        let mut headers: Vec<String> = e.headers.iter().map(|h| h.trim().to_ascii_lowercase()).filter(|h| header_allowed(h, "x") && !looks_like_key(h)).collect();
        headers.sort();
        headers.dedup();
        headers.truncate(MAX_HEADERS);
        let mut env_names: Vec<String> = vec![];
        for n in e.env_names {
            if self.usable(&n) && !env_names.contains(&n) && env_names.len() < MAX_ENV_NAMES {
                env_names.push(n);
            }
        }
        let hint = e.key_hint.filter(|_| e.auth != "none" || !headers.is_empty());
        let name = shown(&e.name);
        let mut provider = json!({"name": name, "api": e.api, "baseUrl": url, "auth": e.auth, "headerNames": headers,
            "models": [], "envNames": env_names, "source": self.client});
        let mut models: Vec<Value> = vec![];
        for m in e.models {
            let id = m["id"].as_str().unwrap_or_default();
            if models.len() >= MAX_MODELS || looks_like_key(id) || models.iter().any(|o| o["id"] == m["id"]) {
                continue;
            }
            provider["models"] = json!([m]);
            if draft_check(&provider).is_ok() {
                models.push(m);
            }
        }
        provider["models"] = json!(models);
        if draft_check(&provider).is_err() {
            return self.skip(&e.name, "Muya cannot use one of its values.");
        }
        let needs_key = e.auth != "none" || !headers.is_empty();
        let mut draft = json!({"client": self.client, "provider": provider, "needsKey": needs_key});
        if let Some(hint) = hint {
            draft["keyHint"] = json!(hint);
        }
        self.drafts.push(draft);
    }
}

fn var<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    env.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty())
}

/// The folder a client keeps its settings in, and the places its files may lie in: the home folder, and a folder
/// outside it that the user named by variable. A relative name would be read against muyad's own folder, so it does not count.
fn folder(home: &Path, env: &[(String, String)], variable: &str, under: &str, default: &str) -> (PathBuf, Vec<PathBuf>) {
    let named = var(env, variable).map(PathBuf::from).filter(|p| p.is_absolute());
    let dir = match &named {
        Some(p) => p.join(under),
        None => home.join(default),
    };
    // A named folder inside the home folder widens nothing, so that a link in it cannot lead out.
    let outside = named.filter(|p| !p.starts_with(home));
    let roots = [Some(home.to_path_buf()), outside].into_iter().flatten().filter_map(|p| p.canonicalize().ok()).collect();
    (dir, roots)
}

/// `Ok(None)`: there is no such file. `Err`: it is there and is not taken.
fn read(path: &Path, roots: &[PathBuf]) -> Result<Option<String>, &'static str> {
    const UNREADABLE: &str = "It could not be read.";
    let real = match path.canonicalize() {
        Ok(real) => real,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Ok(None),
        Err(_) => return Err(UNREADABLE),
    };
    if !roots.iter().any(|root| real.starts_with(root)) {
        return Err("It is a link that leads out of your home folder.");
    }
    // A pipe would otherwise hold the daemon until someone writes to it.
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&real).map_err(|_| UNREADABLE)?;
    let meta = file.metadata().map_err(|_| UNREADABLE)?;
    if !meta.is_file() {
        return Err("It is not a regular file.");
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes).map_err(|_| UNREADABLE)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err("It is larger than 1 MiB.");
    }
    String::from_utf8(bytes).map(Some).map_err(|_| NOT_KNOWN)
}

/// The token of a Claude plan: Muya offers nothing that would use it (§1.5).
fn plan_token(value: &str) -> bool {
    value.contains("sk-ant-oat")
}

fn looks_like_key(s: &str) -> bool {
    KEY_STARTS.iter().any(|p| s.starts_with(p)) || s.contains("sk-ant-") || (s.starts_with("eyJ") && s.matches('.').count() == 2)
}

/// A name of a file's own making as the page may show it.
fn shown(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
    let name = name.trim();
    if name.is_empty() || looks_like_key(name) {
        "entry".into()
    } else {
        name.into()
    }
}

const SECRET_WORDS: [&str; 15] =
    ["KEY", "KEYS", "APIKEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "PASS", "PWD", "AUTH", "CREDENTIAL", "CREDENTIALS", "PAT", "BEARER", "HEADERS"];

/// Whether the last word, a number behind it aside, says that the variable holds a secret. A key in capitals does not.
fn secret_word_last(n: &str) -> bool {
    n.rsplit('_').map(|w| w.trim_end_matches(|c: char| c.is_ascii_digit())).find(|w| !w.is_empty()).is_some_and(|w| SECRET_WORDS.contains(&w))
}

/// The form of a variable's name. A key often has it too, so the form alone never takes one.
fn env_name_form(n: &str) -> bool {
    n.len() <= 128
        && n.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
        && n.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && (n.len() < 20 || n.contains('_'))
        && !["MUYA_", "PI_"].iter().any(|p| n.starts_with(p))
        // HF_TOKEN is a name; a key start with digits after it is taken for a key.
        && !KEY_STARTS.iter().any(|p| n.starts_with(p) || n.strip_prefix(&p.to_ascii_uppercase()).is_some_and(|r| r.bytes().any(|b| b.is_ascii_digit())))
}

/// The stored form of an address, without the query parameters that carry a credential.
fn address(raw: &str) -> Result<String, &'static str> {
    if raw.contains("{env:") || raw.contains("{file:") || raw.contains("${") {
        return Err("Its address comes from a variable or a file.");
    }
    let mut url = Url::parse(raw.trim()).map_err(|_| "Its address is not a web address.")?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Its address has a user name or a password in it.");
    }
    if url.query().is_some() {
        let kept: Vec<(String, String)> =
            url.query_pairs().filter(|(n, v)| !credential_param(n) && !looks_like_key(v)).map(|(n, v)| (n.into_owned(), v.into_owned())).collect();
        url.set_query(None);
        if !kept.is_empty() {
            url.query_pairs_mut().extend_pairs(kept);
        }
    }
    if url.path().split('/').any(looks_like_key) {
        return Err(HOLDS_KEY);
    }
    normal_url(url.as_str()).map_err(|_| "Its address cannot be used.")
}

fn text(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn table(v: &Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

fn model(id: &str, context: &Value, output: &Value) -> Value {
    let mut m = json!({"id": id});
    for (field, value) in [("contextWindow", context), ("maxTokens", output)] {
        if let Some(n) = value.as_u64().filter(|n| (1..=10_000_000).contains(n)) {
            m[field] = json!(n);
        }
    }
    m
}

fn known_layout(v: &Value, keys: &[&str], tables: &[&str]) -> bool {
    let Some(map) = v.as_object() else { return false };
    (map.is_empty() || map.keys().any(|k| keys.contains(&k.as_str()))) && tables.iter().all(|t| map.get(*t).is_none_or(Value::is_object))
}

fn codex(home: &Path, env: &[(String, String)]) -> Out {
    let mut out = Out::new("codex", env);
    let (dir, roots) = folder(home, env, "CODEX_HOME", "", ".codex");
    let mut profiles: Vec<PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.file_name().to_string_lossy().ends_with(".config.toml"))
        .map(|f| f.path())
        .collect();
    profiles.sort();
    profiles.truncate(MAX_PROFILES);
    // `config.toml` first: a profile lies over it.
    let mut files: Vec<Value> = vec![];
    let mut base = Value::Null;
    for (at, path) in std::iter::once(dir.join("config.toml")).chain(profiles).enumerate() {
        let Some(content) = out.file(&path, &roots) else { continue };
        let parsed = toml_edit::de::from_str::<Value>(&content).ok().filter(|v| known_layout(v, &CODEX_KEYS, &["model_providers"]));
        let Some(parsed) = parsed else {
            out.unreadable_format(&path);
            continue;
        };
        // Before any table is compared with another: the work grows with the square of their number.
        if parsed["model_providers"].as_object().is_some_and(|p| p.len() > MAX_ENTRIES) {
            let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            out.skip(&file, TOO_MANY);
            continue;
        }
        if at == 0 {
            base = parsed.clone();
        }
        files.push(parsed);
    }
    // What a provider is once a file lies over `config.toml`. A profile that changes one gives a second entry.
    let in_effect = |file: &Value, id: &str| {
        let mut p = base["model_providers"][id].clone();
        if let Some(over) = file["model_providers"].get(id) {
            merge(&mut p, over.clone());
        }
        p
    };
    let mut providers: Vec<(String, Value, Vec<Value>)> = vec![];
    for file in &files {
        for id in table(&file["model_providers"]).keys() {
            let p = in_effect(file, id);
            if !providers.iter().any(|(other, q, _)| other == id && *q == p) {
                providers.push((id.clone(), p, vec![]));
            }
        }
    }
    for file in &files {
        let Some(name) = text(&file["model"]) else { continue };
        let Some(id) = text(&file["model_provider"]).or_else(|| text(&base["model_provider"])) else { continue };
        let p = in_effect(file, id);
        if let Some((.., models)) = providers.iter_mut().find(|(other, q, _)| other == id && *q == p) {
            models.push(model(name, &file["model_context_window"], &Value::Null));
        }
    }
    // Bedrock needs no table of its own.
    if files.iter().any(|f| text(&f["model_provider"]) == Some("amazon-bedrock")) && !providers.iter().any(|(id, ..)| id == "amazon-bedrock") {
        providers.push(("amazon-bedrock".into(), Value::Null, vec![]));
    }
    for (id, p, models) in &providers {
        let name = text(&p["name"]).unwrap_or(id);
        let token = text(&p["experimental_bearer_token"]);
        let plain = table(&p["http_headers"]);
        for value in token.into_iter().chain(plain.values().filter_map(Value::as_str)) {
            out.secret(value);
        }
        let from_env = table(&p["env_http_headers"]);
        let key_env = text(&p["env_key"]);
        for name in key_env.into_iter().chain(from_env.values().filter_map(Value::as_str)) {
            out.variable(name);
        }
        if id == "amazon-bedrock" || !p["aws"].is_null() {
            out.skip(name, "It uses Amazon Bedrock.");
        } else if CODEX_BUILT_IN.contains(&id.as_str()) {
            out.skip(name, "Codex has this provider built in.");
        } else if p["requires_openai_auth"] == true {
            out.skip(name, "It uses the ChatGPT or OpenAI sign-in of Codex.");
        } else if !p["auth"].is_null() || !p["gateway_oauth"].is_null() {
            out.skip(name, HELPER);
        } else if token.into_iter().chain(plain.values().filter_map(Value::as_str)).any(plan_token) {
            out.skip(name, PLAN);
        } else if text(&p["wire_api"]).is_some_and(|w| w != "responses") {
            out.skip(name, "It uses a format Codex no longer supports.");
        } else {
            let mut e = Entry { name: name.into(), api: "openai-responses", address: text(&p["base_url"]).unwrap_or_default().into(), auth: "none", ..Default::default() };
            if let Some(query) = p["query_params"].as_object().filter(|q| !q.is_empty()) {
                if let Ok(mut url) = Url::parse(&e.address) {
                    url.query_pairs_mut().extend_pairs(query.iter().filter_map(|(k, v)| Some((k, v.as_str()?))));
                    e.address = url.into();
                }
            }
            e.env_names = key_env.into_iter().chain(from_env.values().filter_map(Value::as_str)).map(str::to_string).collect();
            let all_headers: Vec<&String> = plain.keys().chain(from_env.keys()).collect();
            let named = |n: &str| all_headers.iter().any(|h| h.eq_ignore_ascii_case(n));
            e.auth = if key_env.is_some() || token.is_some() || named("authorization") {
                "bearer"
            } else if named("x-api-key") {
                "x-api-key"
            } else {
                "none"
            };
            e.headers = all_headers.iter().map(|h| h.to_string()).collect();
            // A name that is not taken is not shown either.
            let from = |n: &str| format!("your Codex setup reads it from {n}");
            e.key_hint = match key_env {
                Some(n) if out.usable(n) => Some(from(n)),
                _ if token.is_some() || !plain.is_empty() => Some("your Codex setup has it in the file".into()),
                Some(_) => Some(from("a variable")),
                None => match from_env.values().filter_map(Value::as_str).find(|n| out.usable(n)) {
                    Some(n) => Some(from(n)),
                    None => (!from_env.is_empty()).then(|| from("a variable")),
                },
            };
            e.models = models.clone();
            out.add(e);
        }
    }
    out
}

/// Later files lie over earlier ones, object by object, as opencode loads them.
fn merge(into: &mut Value, from: Value) {
    match (into, from) {
        (Value::Object(into), Value::Object(from)) => {
            for (k, v) in from {
                merge(into.entry(k).or_insert(Value::Null), v);
            }
        }
        (into, from) => *into = from,
    }
}

/// `{env:X}` gives the name `X`; a `{file:…}` target is never opened.
fn reference(value: &str) -> Option<&str> {
    value.split("{env:").nth(1)?.split('}').next()
}

fn parse_jsonc(content: &str) -> Option<Value> {
    serde_json::from_str(&strip_jsonc(content.trim_start_matches('\u{feff}'))).ok()
}

fn opencode(home: &Path, env: &[(String, String)]) -> Out {
    let mut out = Out::new("opencode", env);
    let (dir, roots) = folder(home, env, "XDG_CONFIG_HOME", "opencode", ".config/opencode");
    let mut merged = json!({});
    for file in ["opencode.json", "opencode.jsonc"] {
        let path = dir.join(file);
        let Some(content) = out.file(&path, &roots) else { continue };
        let Some(parsed) = parse_jsonc(&content).filter(|v| known_layout(v, &OPENCODE_KEYS, &["provider", "providers"])) else {
            out.unreadable_format(&path);
            continue;
        };
        merge(&mut merged, parsed);
    }
    // The newer layout wins where both name the same provider.
    let mut providers = table(&merged["provider"]);
    providers.extend(table(&merged["providers"]));
    for (id, p) in &providers {
        let name = text(&p["name"]).unwrap_or(id);
        let options = if p["settings"].is_object() { &p["settings"] } else { &p["options"] };
        let mut headers = table(&p["options"]["headers"]);
        headers.extend(table(&p["headers"]));
        let key = text(&options["apiKey"]);
        let token = text(&options["authToken"]);
        for value in key.into_iter().chain(token).chain(headers.values().filter_map(Value::as_str)) {
            match reference(value) {
                Some(name) => out.variable(name),
                None if !value.starts_with("{file:") => out.secret(value),
                None => {}
            }
        }
        for name in p["env"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            out.variable(name);
        }
        if key.into_iter().chain(token).chain(headers.values().filter_map(Value::as_str)).any(plan_token) {
            out.skip(name, PLAN);
            continue;
        }
        let package = text(&p["package"]).or_else(|| text(&p["npm"])).map(|p| p.trim_start_matches("aisdk:"));
        let api = match package.or(match id.as_str() {
            "openai" => Some("@ai-sdk/openai"),
            "anthropic" => Some("@ai-sdk/anthropic"),
            _ => None,
        }) {
            Some("@ai-sdk/openai-compatible") => "openai-completions",
            Some("@ai-sdk/openai") => "openai-responses",
            Some("@ai-sdk/anthropic") => "anthropic-messages",
            _ => {
                out.skip(name, "Muya cannot use its package.");
                continue;
            }
        };
        let mut at = text(&options["baseURL"]).or_else(|| text(&p["api"])).unwrap_or_default().to_string();
        // The AI SDK's address ends in /v1, Pi adds that itself for this format.
        if api == "anthropic-messages" {
            at = at.trim_end_matches('/').trim_end_matches("/v1").to_string();
        }
        let mut e = Entry { name: name.into(), api, address: at, ..Default::default() };
        e.auth = if token.is_some() {
            "bearer"
        } else if api == "anthropic-messages" {
            "x-api-key"
        } else if key.is_none() && loopback(&e.address) && p["env"].as_array().is_none_or(Vec::is_empty) {
            "none"
        } else {
            "bearer"
        };
        let listed: Vec<&str> = p["env"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let secret = token.or(key);
        e.env_names = secret.into_iter().chain(headers.values().filter_map(Value::as_str)).filter_map(reference).chain(listed.iter().copied()).map(str::to_string).collect();
        e.headers = headers.keys().cloned().collect();
        let from = |n: &str| format!("your opencode setup reads it from {n}");
        e.key_hint = match secret {
            Some(v) if v.starts_with("{file:") => Some(from("a file")),
            Some(v) => match reference(v) {
                Some(n) => Some(from(if out.usable(n) { n } else { "a variable" })),
                None => Some("your opencode setup has it in the file".into()),
            },
            None => match listed.iter().find(|n| out.usable(n)) {
                Some(n) => Some(from(n)),
                None => (!listed.is_empty()).then(|| from("a variable")),
            },
        };
        for (key, m) in table(&p["models"]) {
            if m["disabled"] == true {
                continue;
            }
            let id = text(&m["modelID"]).or_else(|| text(&m["id"])).unwrap_or(&key);
            let mut entry = model(id, &m["limit"]["context"], &m["limit"]["output"]);
            if let Some(label) = text(&m["name"]).filter(|l| !looks_like_key(l)) {
                entry["name"] = json!(shown(label));
            }
            if m["reasoning"] == true || m["capabilities"]["reasoning"] == true {
                entry["reasoning"] = json!(true);
            }
            let takes = |v: &Value| v.as_array().is_some_and(|a| a.iter().any(|x| x == "image"));
            if takes(&m["modalities"]["input"]) || takes(&m["capabilities"]["input"]) {
                entry["images"] = json!(true);
            }
            e.models.push(entry);
        }
        out.add(e);
    }
    out
}

fn loopback(address: &str) -> bool {
    Url::parse(address).ok().and_then(|u| u.host_str().map(|h| matches!(h, "localhost" | "127.0.0.1" | "[::1]"))).unwrap_or(false)
}

fn claude(home: &Path, env: &[(String, String)]) -> Out {
    const MODELS: [&str; 4] = ["ANTHROPIC_MODEL", "ANTHROPIC_DEFAULT_OPUS_MODEL", "ANTHROPIC_DEFAULT_SONNET_MODEL", "ANTHROPIC_DEFAULT_HAIKU_MODEL"];
    const SECRETS: [&str; 4] = ["ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN", "AWS_BEARER_TOKEN_BEDROCK"];
    const NAME: &str = "Claude Code gateway";
    let mut out = Out::new("claude", env);
    let (dir, roots) = folder(home, env, "CLAUDE_CONFIG_DIR", "", ".claude");
    let path = dir.join("settings.json");
    let mut settings = Value::Null;
    if let Some(content) = out.file(&path, &roots) {
        match parse_jsonc(&content).filter(|v| known_layout(v, &CLAUDE_KEYS, &["env"])) {
            Some(v) => settings = v,
            None => out.unreadable_format(&path),
        }
    }
    let in_file = |name: &str| text(&settings["env"][name]);
    // The settings win over the environment, as they do in Claude Code.
    let of = |name: &str| in_file(name).or_else(|| var(env, name).map(str::trim));
    let custom = of("ANTHROPIC_CUSTOM_HEADERS").unwrap_or_default();
    let custom_headers: Vec<(&str, &str)> = custom.lines().filter_map(|l| l.split_once(':')).map(|(n, v)| (n.trim(), v.trim())).collect();
    for (_, value) in &custom_headers {
        out.secret(value);
    }
    // Both places: the one that lost may still be a key.
    for name in SECRETS {
        for value in in_file(name).into_iter().chain(var(env, name)) {
            out.secret(value);
        }
    }
    let on = |name: &str| of(name).is_some_and(|v| !matches!(v, "0" | "false"));
    let cloud = [
        ("CLAUDE_CODE_USE_BEDROCK", "Amazon Bedrock", "It uses Amazon Bedrock."),
        ("CLAUDE_CODE_USE_VERTEX", "Google Vertex AI", "It uses Google Vertex AI."),
        ("CLAUDE_CODE_USE_FOUNDRY", "Microsoft Foundry", "It uses Microsoft Foundry."),
    ];
    let mut elsewhere = false;
    for (variable, name, reason) in cloud {
        if on(variable) {
            out.skip(name, reason);
            elsewhere = true;
        }
    }
    let helper = !settings["apiKeyHelper"].is_null();
    let at = of("ANTHROPIC_BASE_URL");
    let used = ["ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY", "ANTHROPIC_CUSTOM_HEADERS"].iter().any(|n| of(n).is_some_and(plan_token));
    // Beside a gateway's own key the plan's token is of no matter.
    let plan = used || (at.is_none() && of("CLAUDE_CODE_OAUTH_TOKEN").is_some_and(plan_token));
    if plan {
        out.skip(NAME, PLAN);
    } else if helper {
        out.skip(NAME, HELPER);
    } else if let (Some(at), false) = (at, elsewhere) {
        let secret = ["ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY"].into_iter().find(|n| of(n).is_some());
        let mut e = Entry { name: NAME.into(), api: "anthropic-messages", address: at.into(), ..Default::default() };
        e.auth = if secret == Some("ANTHROPIC_API_KEY") { "x-api-key" } else { "bearer" };
        e.headers = custom_headers.iter().map(|(n, _)| n.to_string()).collect();
        e.env_names = secret.into_iter().chain((!custom_headers.is_empty()).then_some("ANTHROPIC_CUSTOM_HEADERS")).map(str::to_string).collect();
        e.key_hint = secret.map(|n| match in_file(n) {
            Some(_) => "your Claude Code setup has it in the file".into(),
            None => format!("your Claude Code setup reads it from {n}"),
        });
        for name in MODELS {
            if let Some(id) = of(name) {
                e.models.push(json!({"id": id}));
            }
        }
        out.add(e);
    }
    out
}

#[cfg(test)]
#[path = "provider_import_tests.rs"]
mod tests;
