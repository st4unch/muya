//! `Control::Rpc` handler (protocol minor 2): the app's calls into muya-core logic that muyad owns or
//! hosts — session history / search / export, the schedules (muyad is the single owner of the timers,
//! D8) and the preferences stored by muya-core. One JSON object in, one JSON value out; errors are
//! plain English messages the UI can show as they are.

use muya_core::background::notice::Kind;
use crate::Muyad;
use crate::rpc_agents;
use crate::rpc_git as git;
use muya_core::{agents, app_prefs, claude_settings, credstore, cyberark, debuglog, history, migrate, schedules, sessions, ssh, workspace_roots};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Weak;
use std::sync::atomic::AtomicBool;

/// The one answer every secret-touching method gives until the Touch ID / unlock decision (S6):
/// the daemon holds no unlocked vault, so it never sees a master password or a secret value.
pub const LOCKED: &str = muya_core::credstore::LOCKED_MSG;
const QUEUE_OFF: &str = "not enabled in this build";
/// Longest transcript text returned by `sessions.transcript`.
const MAX_TRANSCRIPT: usize = 256 * 1024;

#[derive(Deserialize)]
struct ConnectParams {
    id: String,
    cols: Option<u16>,
    rows: Option<u16>,
}

const CYBERARK_LOGON: &str = "Log on to CyberArk first (SSH > CyberArk tab).";

pub struct Rpc {
    schedules: schedules::ScheduleState,
    /// The agents without a terminal (`background.*`).
    background: Option<std::sync::Arc<muya_core::background::manager::Manager>>,
    /// The crews they form (`background.crew.*`).
    crews: Option<std::sync::Arc<muya_core::background::crew_run::Crews>>,
    /// Installing Pi and signing it in (`background.pi.*`).
    pi: Option<std::sync::Arc<muya_core::background::pi_setup::PiSetup>>,
    /// Custom model providers (`background.config.*`).
    providers: Option<std::sync::Arc<muya_core::background::providers::Providers>>,
    /// Their test and model list.
    tester: Option<std::sync::Arc<muya_core::background::provider_test::Tester>>,
    muyad: Weak<Muyad>,
    /// The password store, shared with the MCP broker (`MuyadBrokerHost`). Same file and format as classic Muya
    /// (`~/.claude/muya-ssh-vault.enc`, `muya_core::credstore`): a classic user's vault opens here unchanged.
    vault: std::sync::Arc<credstore::CredStore>,
    /// When a person last used the store (unlock, or the app's interaction pings): see `vault_idle`.
    idle: std::sync::Arc<crate::vault_idle::IdleClock>,
    /// Whether a change of the master password runs now.
    changing: crate::rpc_vault::Changing,
    cyberark: std::sync::Arc<cyberark::CyberarkState>,
    metrics: rpc_agents::MetricsState,
    /// P10: the bridge (local socket + remote pairing); None = this Rpc serves no bridge.
    bridge: Option<crate::bridge_host::MuyadBridgeHost>,
    /// Host of `sessions.send_command`, built on first use (it only needs the daemon's terminals).
    send_host: std::sync::OnceLock<crate::broker_host::MuyadBrokerHost>,
    /// The resources inventory (`resources.inventory*`); None = this Rpc does not know those methods.
    inventory: Option<std::sync::Arc<crate::inventory_host::InventoryHost>>,
    /// Notes vault sync (`notes_sync.*`); None = this Rpc does not know those methods.
    sync: Option<crate::sync_host::SyncHost>,
    extension: Option<Box<dyn crate::Extension>>,
}

#[derive(Deserialize)]
struct TailParams {
    id: u64,
    #[serde(default)]
    lines: Option<usize>,
}

#[derive(Deserialize)]
struct SendCommandParams {
    /// Terminal ids the operator picked in the app.
    ids: Vec<u64>,
    text: String,
}

#[derive(Deserialize)]
struct CwdParams {
    cwd: String,
}

#[derive(Deserialize)]
struct DiffParams {
    cwd: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    staged: bool,
}

#[derive(Deserialize)]
struct LogParams {
    cwd: String,
    #[serde(default = "default_log_limit")]
    limit: usize,
    #[serde(default)]
    skip: usize,
}

fn default_log_limit() -> usize {
    50
}

#[derive(Deserialize)]
struct PlanStatusParams {
    cwd: String,
    slug: String,
    status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TitlesParams {
    ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TranscriptParams {
    session_id: String,
    cwd: String,
    #[serde(default = "default_turns")]
    limit: usize,
    #[serde(default)]
    query: Option<String>,
}

fn default_turns() -> usize {
    40
}

#[derive(Deserialize)]
struct IdOnly {
    id: String,
}

#[derive(Deserialize)]
struct AgentsParams {
    #[serde(default)]
    all: bool,
}

#[derive(Deserialize)]
struct QueryParams {
    #[serde(default)]
    query: String,
}

#[derive(Deserialize)]
struct SearchParams {
    query: String,
    #[serde(default)]
    sessions: Vec<sessions::SessionRef>,
    /// Also search every other conversation of the three agents, live ones included.
    #[serde(default)]
    all: bool,
    #[serde(default)]
    filter: muya_core::history_search::Filter,
    /// Answer with the matches and what is not among them, instead of the matches alone.
    #[serde(default)]
    report: bool,
}

#[derive(Deserialize)]
struct AroundParams {
    #[serde(flatten)]
    session: sessions::SessionRef,
    message: Option<u64>,
    query: Option<String>,
    limit: usize,
}

/// `sessions.history`: which agents' past sessions to list (default `["claude"]`, the original shape).
#[derive(Deserialize, Default)]
struct HistoryParams {
    #[serde(default)]
    agents: Option<Vec<String>>,
}

/// `sessions.rename`: a transcript path (from `sessions.history`) and the new name.
#[derive(Deserialize)]
struct RenameParams {
    path: String,
    name: String,
}

/// `sessions.name_claude`: a terminal and the name its tab has now.
#[derive(Deserialize)]
struct NameClaudeParams {
    id: u64,
    name: String,
}

/// `sessions.archive` / `sessions.restore`: transcript paths (live ones for archive, archived ones for restore) and, for archive, the ids of running sessions.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HousekeepParams {
    paths: Vec<String>,
    #[serde(default)]
    live_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportParams {
    session_id: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    path: Option<String>,
    dest: String,
    /// The caller asked the operator and got a yes: replace `dest` if it exists.
    #[serde(default)]
    overwrite: bool,
}

#[derive(Deserialize)]
struct JobParams {
    job: schedules::JobInput,
}

#[derive(Deserialize)]
struct IdParams {
    id: String,
    #[serde(default)]
    enabled: bool,
}

fn parse<T: serde::de::DeserializeOwned>(params: &str) -> Result<T, String> {
    serde_json::from_str(params).map_err(|e| format!("bad parameters: {e}"))
}

fn parse_or_default<T: serde::de::DeserializeOwned>(params: &str) -> Result<T, String> {
    parse(if params.trim().is_empty() { "{}" } else { params })
}

#[derive(Deserialize)]
struct SidParams {
    sid: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultAddParams {
    label: String,
    #[serde(default)]
    description: String,
    secret_kind: String,
    secret: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    group: String,
}

#[derive(Deserialize)]
struct VaultIdParams {
    id: String,
}

/// `vault.save`: the Password Store's add/edit form (same shape as classic's `credstore_cred_upsert`).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultSaveParams {
    #[serde(default)]
    id: Option<String>,
    label: String,
    #[serde(default)]
    username: String,
    secret_kind: String,
    secret: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    group: String,
}

#[derive(Deserialize)]
struct VaultDestParams {
    dest: String,
}

#[derive(Deserialize)]
struct VaultExportMasterParams {
    dest: String,
    master: String,
}

#[derive(Deserialize)]
struct VaultExportCredParams {
    id: String,
    dest: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultImportParams {
    label: String,
    #[serde(default)]
    username: String,
    #[serde(default = "default_key_kind")]
    secret_kind: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    group: String,
    src_path: String,
}

fn default_key_kind() -> String {
    "key".into()
}

/// The Password Store methods that read, change or write out secret material: only the app's own connection (the
/// operator) may call them. Agents use the broker, which has no such op; this keeps a future path that forwards agent
/// calls here from reaching the vault.
pub fn vault_operator_only(method: &str) -> bool {
    matches!(
        method,
        "vault.reveal" | "vault.save" | "vault.remove" | "vault.add" | "vault.update" | "vault.export_backup" | "vault.export_master" | "vault.export_cred" | "vault.import_key" | "vault.import_secret"
            | "vault.change_password" | "vault.init" | "vault.unlock" | "vault.lock" | "vault.activity" | "vault.put_back_seen" | "vault.touchid.enable" | "vault.touchid.disable" | "vault.touchid.request"
    )
}

#[derive(Deserialize)]
struct VaultMasterParams {
    master: String,
}

#[derive(Deserialize, Default)]
struct VaultUnlockParams {
    /// The master password. Absent + `biometric: true` = Touch ID, with the enclave's answer to `vault.touchid.request`.
    #[serde(default)]
    master: Option<String>,
    #[serde(default)]
    biometric: bool,
    #[serde(default)]
    ephemeral: Option<String>,
    #[serde(default)]
    shared: Option<zeroize::Zeroizing<String>>,
    /// After a master-password unlock, seal the key again for the enclave key that this Mac has already.
    #[serde(default, rename = "enableTouchId")]
    enable_touch_id: bool,
}

#[derive(Deserialize)]
struct VaultNamesParams {
    names: Vec<String>,
}

#[derive(Deserialize)]
struct VaultUpdateParams {
    /// Name (label) or id of the credential.
    reference: String,
    secret: String,
}

/// Runs one async credstore call to completion on a private runtime (the RPC handlers are synchronous).
fn run_async<T>(f: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("runtime: {e}"))?.block_on(f)
}

/// A store error that only means "not unlocked" becomes the standard locked text; anything else is shown as it is.
fn locked_or(e: String) -> String {
    if e.to_lowercase().contains("locked") { LOCKED.to_string() } else { e }
}

/// Words for an unlock failure: wrong password vs no file vs damaged file, never a bare "not completed".
pub fn unlock_error(e: &str) -> String {
    let l = e.to_lowercase();
    if l.contains("decryption failed") {
        "Wrong master password.".into()
    } else if l.contains("store not readable") && (l.contains("no such file") || l.contains("not found")) {
        "There is no password store on this Mac yet (~/.claude/muya-ssh-vault.enc).".into()
    } else if l.contains("not a muya ssh vault") || l.contains("store parse") || l.contains("store decode") {
        "The password store file is damaged or is not a Muya vault.".into()
    } else {
        e.to_string()
    }
}

/// Words for a Touch ID failure.
pub fn touchid_error(e: String) -> String {
    let l = e.to_lowercase();
    if l.contains("entitlement") || l.contains("-34018") {
        "Touch ID is not available for this build of Muya (macOS refused Keychain access). Use the master password.".into()
    } else if l.contains("could not be found") || l.contains("not found") {
        "Touch ID is not set up in this app yet — unlock with the master password once and turn Touch ID on.".into()
    } else if l.contains("cancel") || l.contains("user canceled") || l.contains("-128") {
        "Touch ID was cancelled.".into()
    } else if l.contains("decryption failed") {
        "The Touch ID key no longer matches the store (the master password changed). Unlock with the master password and turn Touch ID on again.".into()
    } else {
        e
    }
}

fn to_value<T: serde::Serialize>(v: &T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| format!("encode: {e}"))
}

impl Rpc {
    pub fn with_background(mut self, background: std::sync::Arc<muya_core::background::manager::Manager>, crews: std::sync::Arc<muya_core::background::crew_run::Crews>, pi: std::sync::Arc<muya_core::background::pi_setup::PiSetup>) -> Self {
        self.background = Some(background);
        self.crews = Some(crews);
        self.pi = Some(pi);
        self
    }

    pub fn with_providers(mut self, providers: std::sync::Arc<muya_core::background::providers::Providers>) -> Self {
        self.providers = Some(providers);
        self
    }

    pub fn with_tester(mut self, tester: std::sync::Arc<muya_core::background::provider_test::Tester>) -> Self {
        self.tester = Some(tester);
        self
    }

    pub fn tester(&self) -> Option<std::sync::Arc<muya_core::background::provider_test::Tester>> {
        self.tester.clone()
    }

    /// `background.config.*` (docs/prd-agent-model-providers.md §7.1); the caller was checked to be the app.
    fn config_call(&self, method: &str, params: &str) -> Result<Value, String> {
        use muya_core::background::provider_test::{CancelReq, TestReq};
        use muya_core::background::providers::{ClaudeSignInReq, DefaultReq, GetReq, IdReq, SaveReq};
        // Parsed straight into the typed request, so that a key is never held in a value tree. serde's own text is not
        // shown: it quotes what it could not read.
        fn read<T: serde::de::DeserializeOwned + Default>(params: &str) -> Result<T, String> {
            if params.trim().is_empty() {
                return Ok(T::default());
            }
            serde_json::from_str(params).map_err(|_| "BAD_FIELD: \"params\" holds a field that is unknown or has the wrong type.".to_string())
        }
        let p = self.providers.as_ref().ok_or("model providers are not available here")?;
        let tester = || self.tester.as_ref().ok_or("the provider test is not available here");
        let empty = |()| json!({});
        match method {
            "background.config.claudeSignIn" => p.claude_sign_in(read::<ClaudeSignInReq>(params)?.on).map(empty),
            "background.config.test" => tester()?.test(read::<TestReq>(params)?),
            "background.config.check" => tester()?.check(read::<TestReq>(params)?),
            "background.config.models" => tester()?.models(read::<TestReq>(params)?),
            "background.config.testCancel" => {
                tester()?.cancel(&read::<CancelReq>(params)?.test_id);
                Ok(json!({}))
            }
            "background.config.get" => {
                let q: GetReq = read(params)?;
                let all = p.get(self.background.as_ref().map(|m| m.roles().builtin_pi_models()).unwrap_or_default());
                if q.seen {
                    p.seen();
                }
                Ok(all)
            }
            "background.config.defaultTools" => {
                #[derive(Default, serde::Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Tools { tools: Option<Vec<String>> }
                let tools = read::<Tools>(params)?.tools.ok_or("Give `tools` as a list; use [] to keep defaults off.")?;
                p.set_default_tools(tools).map(empty)
            }
            "background.config.agentsAdd" => p.set_agents_add(read::<ClaudeSignInReq>(params)?.on).map(empty),
            "background.config.share" => p.share(&read::<IdReq>(params)?.id).map(empty),
            "background.config.import" => Ok(p.import()),
            "background.config.save" => p.save(read::<SaveReq>(params)?),
            "background.config.approve" => {
                let q = read::<SaveReq>(params)?;
                let asked = q.id.as_deref().and_then(|id| p.asked_by(id));
                let done = p.approve(q)?;
                if let Some((name, by, at)) = asked {
                    self.tell_decision(Kind::Provider, &name, Some((by, at)), true);
                }
                Ok(done)
            }
            "background.config.remove" => {
                let q: IdReq = read(params)?;
                p.remove(&q.id, q.close_agents).map(empty)
            }
            "background.config.enable" => {
                let q: IdReq = read(params)?;
                p.enable(&q.id, q.on).map(empty)
            }
            "background.config.setDefault" => p.set_default(&read::<DefaultReq>(params)?.model).map(empty),
            "background.config.place" => p.place(&read::<IdReq>(params)?.id),
            "background.config.reject" => {
                let id = read::<IdReq>(params)?.id;
                let asked = p.asked_by(&id);
                p.reject(&id)?;
                if let Some((name, by, at)) = asked {
                    self.tell_decision(Kind::Provider, &name, Some((by, at)), false);
                }
                Ok(json!({}))
            }
            "background.config.endAccess" => {
                // Locked first, so that nothing takes a new copy of a key in between.
                if credstore::is_unlocked(&self.vault) {
                    rpc_agents::vault_lock(self.muyad.upgrade(), &self.vault, self.providers.as_deref())?;
                }
                p.end_access();
                Ok(json!({}))
            }
            #[cfg(feature = "test-hooks")]
            "background.config.testStatus" => Ok(json!({ "grants": p.proxy().status().grants, "heldKeys": p.held_keys(), "waitingKeys": p.waiting_keys(), "handedCopies": p.handed().masks().len() })),
            other => Err(format!("unknown method {other}")),
        }
    }

    /// `background.*`: the app is the operator, so it reaches every agent and answers permission questions.
    fn background_call(&self, method: &str, params: &str) -> Result<Value, String> {
        use muya_core::background::manager::{StartReq, Who::Operator};
        if method.starts_with("background.config.") {
            return self.config_call(method, params);
        }
        let m = self.background.as_ref().ok_or("background agents are not available here")?;
        let v: Value = serde_json::from_str(params).unwrap_or(Value::Null);
        let text = |k: &str| v[k].as_str().ok_or_else(|| format!("{k} missing"));
        let done = |()| Value::Null;
        if matches!(method, "background.tools_approve" | "background.tools_reject") {
            return m.decide_tools(text("id")?, text("group")?, text("requestId")?, text("hash")?, method == "background.tools_approve").map(done);
        }
        let pi = self.pi.as_ref().ok_or("Pi is not available here")?;
        let crews = self.crews.as_ref().ok_or("crews are not available here")?;
        let muyad = self.muyad.upgrade();
        // Why the session that started it was not told yet.
        let message = |mut v: Value| {
            if let Some(said) = muyad.as_ref().zip(v["id"].as_str()).and_then(|(m, id)| m.message_state(id)) {
                v["message"] = json!(said);
            }
            v
        };
        match method {
            "background.crews" => Ok(json!({ "crews": crews.crews(), "runs": crews.runs(Operator).into_iter().map(message).collect::<Vec<_>>() })),
            "background.crew.run" => crews.run(Operator, serde_json::from_value(v.clone()).map_err(|e| e.to_string())?),
            "background.crew.build" => crews.build(text("wish")?, v["change"].as_str().unwrap_or_default()),
            "background.crew.delete" => crews.delete(text("name")?).map(done),
            "background.crew.continue" => crews.go_on(Operator, text("id")?, v["item"].as_str().unwrap_or_default(), text("text")?).map(done),
            "background.crew.stop" => crews.stop(Operator, text("id")?).map(done),
            "background.crew.remove" => crews.remove(text("id")?).map(done),
            "background.pi.status" => Ok(pi.status()),
            "background.pi.models" => Ok(json!({ "models": pi.models()? })),
            "background.pi.install" => pi.install().map(done),
            "background.pi.signIn" => pi.sign_in().map(done),
            "background.pi.cancel" => {
                pi.cancel();
                Ok(Value::Null)
            }
            "background.pi.signOut" => pi.sign_out().map(done),
            "background.list" => Ok(json!({ "agents": m.list(Operator).into_iter().map(brief_agent).map(message).collect::<Vec<_>>() })),
            "background.get" => m.view(Operator, text("id")?).map(message),
            "background.connections" => {
                let switch = self.providers.as_ref().is_some_and(|p| p.claude_user_sign_in());
                Ok(json!({ "claude": muya_core::background::claude::connection_with(switch) }))
            }
            "background.usage" => Ok(muya_core::background::usage::usage(pi.status()["signedIn"] == true)),
            "background.roles" => Ok(json!({
                "roles": m.roles().list(),
                "tools": muya_core::background::tools::groups().map(|(id, name)| json!({"id": id, "name": name})).collect::<Vec<_>>(),
            })),
            // An empty change is the default again.
            "background.role.set" => m.roles().set(text("id")?, serde_json::from_value(v.clone()).map_err(|e| e.to_string())?).map(done),
            "background.start" => m.start(Operator, serde_json::from_value::<StartReq>(v.clone()).map_err(|e| e.to_string())?),
            "background.send" => m.send(Operator, text("id")?, text("text")?).map(done),
            "background.stop" => m.stop(Operator, text("id")?, false).map(done),
            "background.close" => m.stop(Operator, text("id")?, true).map(done),
            "background.answer" => {
                let allow = v["allow"].as_bool().ok_or("allow missing")?;
                m.answer(text("id")?, text("askId")?, allow).map(done)
            }
            "background.remove" => m.remove(text("id")?).map(done),
            o => Err(format!("unknown method {o}")),
        }
    }

    pub fn new(schedules: schedules::ScheduleState) -> Self {
        Self { schedules, muyad: Weak::new(), vault: std::sync::Arc::new(credstore::CredStore::default()), idle: crate::vault_idle::IdleClock::new(), changing: Default::default(), cyberark: std::sync::Arc::default(), metrics: rpc_agents::MetricsState::default(), bridge: None, send_host: std::sync::OnceLock::new(), inventory: None, sync: None, extension: None, background: None, crews: None, pi: None, providers: None, tester: None }
    }

    /// Lets the git/plan methods see the folders of the sessions this daemon spawned.
    fn tell_decision(&self, kind: Kind, name: &str, asked: Option<(String, u64)>, approved: bool) {
        if let (Some(m), Some((by, at))) = (self.muyad.upgrade(), asked) {
            m.tell_decision(kind, name, &by, at, approved);
        }
    }

    pub fn with_muyad(mut self, muyad: Weak<Muyad>) -> Self {
        self.muyad = muyad;
        self
    }

    /// Serve `vault.*` from this store (the same one the broker reads); without it the Rpc keeps its own.
    pub fn with_vault(mut self, vault: std::sync::Arc<credstore::CredStore>) -> Self {
        self.vault = vault;
        self
    }

    /// Share the CyberArk logon with the MCP broker (`ssh_open` / `ssh_session_open` fetch passwords with it).
    pub fn with_cyberark(mut self, c: std::sync::Arc<cyberark::CyberarkState>) -> Self {
        self.cyberark = c;
        self
    }

    /// Count idle time on `clock` (shared with the `vault_idle` watcher).
    pub fn with_idle(mut self, clock: std::sync::Arc<crate::vault_idle::IdleClock>) -> Self {
        self.idle = clock;
        self
    }

    /// Share the typed Resources snapshot with the MCP broker.
    pub(crate) fn discovery_snapshot(&self) -> Result<std::sync::Arc<muya_core::inventory::model::Snapshot>, String> {
        self.inventory.as_ref().ok_or("Resources Inventory is unavailable.")?.discovery_snapshot()
    }

    /// Serve `resources.inventory` and `resources.inventory_refresh` from this host.
    pub fn with_inventory(mut self, host: std::sync::Arc<crate::inventory_host::InventoryHost>) -> Self {
        self.inventory = Some(host);
        self
    }

    pub fn with_bridge(mut self, bridge: crate::bridge_host::MuyadBridgeHost) -> Self {
        self.bridge = Some(bridge);
        self
    }

    pub(crate) fn extension(&self) -> Option<&dyn crate::Extension> {
        self.extension.as_deref()
    }

    pub fn with_extension(mut self, extension: Box<dyn crate::Extension>) -> Self {
        self.extension = Some(extension);
        self
    }

    pub fn with_sync(mut self, sync: crate::sync_host::SyncHost) -> Self {
        self.sync = Some(sync);
        self
    }

    fn vault_unlock(&self, params: &str) -> Result<Value, String> {
        let p: VaultUnlockParams = crate::rpc_vault::parse(if params.trim().is_empty() { "{}" } else { params })?;
        let status = credstore::credstore_status(&self.vault)?;
        if !status.initialized {
            return Err("There is no password store on this Mac yet (~/.claude/muya-ssh-vault.enc).".into());
        }
        if status.unlocked {
            return Ok(json!({ "unlocked": true, "touchId": null, "earlierPassword": credstore::credstore_file_facts().earlier_password }));
        }
        self.idle.touch();
        let mut touch: Value = Value::Null;
        match p.master {
            Some(master) => {
                let master = zeroize::Zeroizing::new(master);
                if master.is_empty() {
                    return Err("Type the master password.".into());
                }
                run_async(credstore::credstore_unlock(master.to_string(), &self.vault)).map_err(|e| unlock_error(&e))?;
                if p.enable_touch_id {
                    // Best effort: the unlock itself already worked, so a Keychain refusal is reported next to it.
                    touch = match credstore::credstore_enable_biometric_unlock(None, &self.vault) {
                        Ok(()) => json!({ "enabled": true }),
                        Err(e) => json!({ "enabled": false, "error": touchid_error(e) }),
                    };
                }
            }
            None if p.biometric => {
                let proof = p.ephemeral.zip(p.shared).map(|(ephemeral, shared)| credstore::enclave::Proof { ephemeral, shared });
                run_async(credstore::credstore_unlock_biometric(proof, &self.vault)).map_err(|e| touchid_error(e))?;
            }
            None => return Err("Type the master password.".into()),
        }
        if let Some(app) = self.muyad.upgrade() {
            if let Some(gateway) = app.gateway() {
                gateway.vault_unlocked();
            }
        }
        if let Some(providers) = &self.providers {
            providers.unlocked();
        }
        // The next agent that waits for the store is told again, also when none waited for this unlock.
        if let Some(background) = &self.background {
            background.store_unlocked();
        }
        self.tell_unlocked();
        Ok(json!({ "unlocked": true, "touchId": touch, "earlierPassword": credstore::credstore_file_facts().earlier_password }))
    }

    /// Every attached app shows the open store. An app that misses it asks again when its window comes back.
    fn tell_unlocked(&self) {
        if let Some(m) = self.muyad.upgrade() {
            let _ = m.emit_event("muya://vault-unlocked", &Value::Null);
        }
    }

    fn on_muyad(&self, f: impl FnOnce(&Muyad) -> Result<Value, String>) -> Result<Value, String> {
        match self.muyad.upgrade() {
            Some(m) => f(&m),
            None => Err("this muyad serves no sessions".into()),
        }
    }

    /// A folder the caller named, accepted only inside Muya's roots (see `rpc_git`).
    fn guard(&self, cwd: &str, cancel: &AtomicBool) -> Result<std::path::PathBuf, String> {
        let spawned = self.muyad.upgrade().map(|m| m.spawn_cwds()).unwrap_or_default();
        git::guard_dir(cwd, &git::all_roots(spawned), cancel)
    }

    /// Runs one call on the calling thread (the connection spawns one thread per call). `cancel` is
    /// polled by the long ones. `caller` comes from the connection's verified peer (`crate::caller_for`).
    pub fn call_as(&self, caller: crate::rpc_bridge::Caller, method: &str, params: &str, cancel: &AtomicBool) -> Result<Value, String> {
        let Some(inventory) = &self.inventory else { return self.call_routed(caller, method, params, cancel) };
        // Both methods spawn processes and list hosts of every project: the app only (PRD §5).
        if matches!(method, "resources.inventory" | "resources.inventory_refresh") {
            if caller != crate::rpc_bridge::Caller::Operator {
                return Err(format!("BadRequest: {method} is app-only"));
            }
            return inventory.call(method);
        }
        let r = self.call_routed(caller, method, params, cancel);
        // Observer only: the `workspace.set_roots` arm is untouched and this starts no scan.
        if method == "workspace.set_roots" && r.is_ok() {
            inventory.roots_pushed();
        }
        r
    }

    fn gateway_call(&self, method: &str, v: Value) -> Result<Value, String> {
        use muya_core::gateway::downstream::{Client, ClientSource, Definition, Failure, Gateway};
        let error = |e: Failure| format!("{}: {}", e.kind, e.message);
        let app = self.muyad.upgrade().ok_or("Gateway unavailable")?;
        let gateway = app.gateway().ok_or("Gateway unavailable")?;
        let name = || v["name"].as_str().ok_or_else(|| "Server name required".to_string());
        let definition = || serde_json::from_value::<Definition>(v["definition"].clone()).map_err(|_| "Invalid server definition".to_string());
        let source = || serde_json::from_value::<ClientSource>(v["source"].clone()).map_err(|_| "Invalid client server".to_string());
        match method {
            "gateway.servers" => Ok(gateway.list()),
            "gateway.audit_query" => Ok(json!({"records": muya_core::gateway::audit::query(
                &muya_core::gateway::audit::audit_dir(), &v["filters"], v["limit"].as_u64().unwrap_or(80).min(100) as usize
            )})),
            "gateway.client_entries" => Ok(gateway.client_entries()),
            "gateway.client_health" => run_async(async { Ok(gateway.client_health().await) }),
            "gateway.client_toggle" => gateway.client_toggle(&source()?, v["enabled"].as_bool().ok_or("Enabled must be a boolean")?).map_err(error),
            "gateway.client_hooks" => Ok(gateway.client_hooks()),
            "gateway.client_hook_preview" | "gateway.client_hook_configure" => {
                let client = serde_json::from_value::<Client>(v["client"].clone()).map_err(|_| "Invalid client")?;
                let enabled = v["enabled"].as_bool().ok_or("Enabled must be a boolean")?;
                if method == "gateway.client_hook_preview" {
                    gateway.client_hook_preview(client, enabled).map_err(error)
                } else {
                    gateway.client_hook_configure(client, enabled, v["consentHash"].as_str()).map_err(error)
                }
            }
            "gateway.client_preview" => gateway.client_preview(&source()?).map_err(error),
            "gateway.client_move" => {
                let source = source()?;
                gateway.client_move(&source, v["consentHash"].as_str(), &self.vault).map_err(error)?;
                let warning = run_async(async { gateway.discover(&source.name, self.vault.as_ref()).await.map_err(error) }).err();
                Ok(json!({"servers": gateway.list()["servers"], "discoveryWarning": warning}))
            }
            "gateway.client_restore" => {
                gateway.client_restore(name()?, &self.vault).map_err(error)?;
                Ok(gateway.list())
            }
            "gateway.oauth_start" => run_async(async { gateway.oauth_start(name()?).await.map_err(error) }),
            "gateway.server_preview" => Gateway::preview(&definition()?).map_err(error),
            "gateway.server_save" => {
                let definition = definition()?;
                let name = definition.name.clone();
                gateway.put(definition, v["consentHash"].as_str()).map_err(error)?;
                let warning = run_async(async { gateway.discover(&name, self.vault.as_ref()).await.map_err(error) }).err();
                Ok(json!({"servers":gateway.list()["servers"], "discoveryWarning":warning}))
            }
            "gateway.server_search_inside" => {
                gateway.set_search_inside(name()?, v["on"].as_bool().ok_or("on must be a boolean")?).map_err(error)?;
                Ok(gateway.list())
            }
            "gateway.server_enabled" => {
                gateway.enable(name()?, v["enabled"].as_bool().ok_or("Enabled must be a boolean")?).map_err(error)?;
                Ok(gateway.list())
            }
            // An agent-added server waits for the operator: approving turns it on and finds its tools (the
            // credential is resolved only now); rejecting deletes it.
            "gateway.server_approve" => {
                let name = name()?;
                let asked = gateway.asked_by(name);
                let approve = if v["allow"].as_bool() == Some(true) { Gateway::allow } else { Gateway::approve };
                approve(gateway, name, v["consentHash"].as_str(), &muya_core::gateway::downstream::system_addresses).map_err(error)?;
                self.tell_decision(Kind::Server, name, asked, true);
                let warning = run_async(async { gateway.discover(name, self.vault.as_ref()).await.map_err(error) }).err();
                Ok(json!({"servers":gateway.list()["servers"], "discoveryWarning":warning}))
            }
            "gateway.server_reject" => {
                let name = name()?;
                let asked = gateway.asked_by(name);
                gateway.reject(name).map_err(error)?;
                self.tell_decision(Kind::Server, name, asked, false);
                Ok(gateway.list())
            }
            // Standing approvals. App-only, and no answer to an agent speaks of them.
            "gateway.rules" => gateway.rules().map_err(error),
            "gateway.rule_remove" => {
                let id = v["id"].as_str().ok_or("Rule id required")?;
                gateway.rule_remove(id, v["switchOff"].as_bool().ok_or("switchOff must be a boolean")?).map_err(error)
            }
            "gateway.server_remove" => {
                gateway.remove(name()?).map_err(error)?;
                Ok(gateway.list())
            }
            "gateway.server_discover" => {
                let name = name()?;
                run_async(async { gateway.discover(name, self.vault.as_ref()).await.map_err(error) })?;
                Ok(gateway.list())
            }
            // Per-server tool policies. All app-only: an agent must never loosen or read its own limits.
            "gateway.tool_policies" => gateway.tool_policies(name()?).map_err(error),
            "gateway.tool_policy_save" => {
                let tool = v["tool"].as_str().ok_or("Tool name required")?;
                gateway.tool_policy_save(name()?, tool, &v["policy"]).map_err(error)
            }
            "gateway.inner_policy_save" => {
                let id = v["id"].as_str().ok_or("Inner id required")?;
                gateway.inner_policy_save(name()?, id, v.get("mode").ok_or("Mode required")?).map_err(error)?;
                Ok(json!({"ok": true}))
            }
            "gateway.tool_policy_reset" => {
                let tool = v["tool"].as_str().ok_or("Tool name required")?;
                gateway.tool_policy_reset(name()?, tool).map_err(error)?;
                Ok(json!({"ok": true}))
            }
            "gateway.tool_test" => {
                let tool = v["tool"].as_str().ok_or("Tool name required")?;
                let arguments = v.get("arguments").filter(|a| !a.is_null()).cloned().unwrap_or_else(|| json!({}));
                run_async(async { gateway.tool_test(name()?, tool, &arguments, self.vault.as_ref()).await.map_err(error) })
            }
            "gateway.calls_pending" => Ok(gateway.calls_pending()),
            "gateway.call_decide" => {
                let id = v["id"].as_str().ok_or("Call id required")?;
                let hash = v["hash"].as_str().ok_or("Call hash required")?;
                let allow = v["allow"].as_bool().ok_or("allow must be a boolean")?;
                gateway.call_decide(id, hash, allow).map_err(error)?;
                Ok(json!({"ok": true}))
            }
            _ => Err("Unknown gateway operation".into()),
        }
    }

    fn call_routed(&self, caller: crate::rpc_bridge::Caller, method: &str, params: &str, cancel: &AtomicBool) -> Result<Value, String> {
        if vault_operator_only(method) && caller != crate::rpc_bridge::Caller::Operator {
            return Err("the Password Store's unlock / reveal / edit / export / import and its settings are operator-only: use the Password Store tab".into());
        }
        // Resume facts decide what runs at the next login (D22): an agent must not set its own resume flags.
        if matches!(method, "refresh.status" | "refresh.now" | "refresh.all" | "refresh.cancel" | "sessions.annotate" | "sessions.close" | "sessions.registry" | "restore.begin" | "restore.now" | "restore.status")
            && caller != crate::rpc_bridge::Caller::Operator
        {
            return Err(format!("BadRequest: {method} is app-only"));
        }
        // A probe can raise a macOS consent dialog: only the app (the person) may start one.
        if method == "folder_access.probe" && caller != crate::rpc_bridge::Caller::Operator {
            return Err("BadRequest: folder_access.probe is app-only".into());
        }
        // Tab names are the app's: no agent needs other sessions' titles.
        // What was said is masked for agents, and only the tools search_history and read_history do that.
        if matches!(method, "sessions.tail" | "sessions.send_command" | "sessions.titles" | "sessions.rename" | "sessions.name_claude" | "sessions.search" | "sessions.around" | "sessions.history" | "sessions.export" | "sessions.transcript"
            | "sessions.archive" | "sessions.archived" | "sessions.restore")
            && caller != crate::rpc_bridge::Caller::Operator {
            return Err(format!("BadRequest: {method} is app-only"));
        }
        if matches!(method, "gateway.search_models" | "gateway.search_test" | "gateway.search_status")
            && caller != crate::rpc_bridge::Caller::Operator
        {
            return Err(format!("BadRequest: {method} is app-only"));
        }
        if matches!(method, "gateway.servers" | "gateway.oauth_start" | "gateway.audit_query" |
            "gateway.client_entries" | "gateway.client_health" | "gateway.client_toggle" | "gateway.client_hooks" |
            "gateway.client_hook_preview" | "gateway.client_hook_configure" | "gateway.client_preview" |
            "gateway.client_move" | "gateway.client_restore" | "gateway.server_preview" | "gateway.server_save"
            | "gateway.server_enabled" | "gateway.server_remove" | "gateway.server_discover"
            | "gateway.server_search_inside" | "gateway.inner_policy_save" | "gateway.server_approve" | "gateway.server_reject" | "gateway.rules" | "gateway.rule_remove" | "gateway.tool_policies" | "gateway.tool_policy_save"
            | "gateway.tool_policy_reset" | "gateway.tool_test" | "gateway.calls_pending" | "gateway.call_decide")
        {
            if caller != crate::rpc_bridge::Caller::Operator {
                return Err(format!("BadRequest: {method} is app-only"));
            }
            return self.gateway_call(method, parse_or_default(params)?);
        }
        if let Some(bridge) = &self.bridge {
            if let Some(r) = crate::rpc_bridge::call(bridge, method, caller, || parse_or_default::<Value>(params)) {
                return r;
            }
        }
        if let Some(sync) = &self.sync {
            if let Some(r) = crate::rpc_notes_sync::call(sync, method, caller, params) {
                return r;
            }
        }
        if let Some(r) = self.extension().and_then(|ext| ext.call(method, caller, params)) {
            return r;
        }
        match method {
            "sessions.history" => {
                let p: HistoryParams = serde_json::from_str(params).unwrap_or_default(); // empty or null: the old shape
                match p.agents {
                    None => to_value(&history::list_session_history()?),
                    Some(agents) => to_value(&history::list_session_history_for(&agents)?),
                }
            }
            "sessions.rename" => {
                let p: RenameParams = parse(params)?;
                Ok(json!({ "name": history::rename_session(&p.path, &p.name)? }))
            }
            // Today's Clean up → Archive / Restore (src-tauri history.rs): files only ever move, between ~/.claude/projects and Muya's session-archive.
            "sessions.archived" => to_value(&history::list_archived_sessions()?),
            "sessions.archive" => {
                let p: HousekeepParams = parse(params)?;
                to_value(&history::archive_sessions(p.paths, p.live_ids)?)
            }
            "sessions.restore" => {
                let p: HousekeepParams = parse(params)?;
                to_value(&history::restore_sessions(p.paths)?)
            }
            "sessions.search" => {
                let p: SearchParams = parse(params)?;
                let found = muya_core::history_search::search_page(&p.query, &p.sessions, p.all, &p.filter, cancel);
                if p.report { to_value(&found) } else { to_value(&found.matches) }
            }
            "sessions.around" => {
                let p: AroundParams = parse(params)?;
                to_value(&muya_core::history_search::around(&p.session, p.message, p.limit, p.query.as_deref())?)
            }
            "sessions.export" => {
                let p: ExportParams = parse(params)?;
                sessions::export_session_markdown_blocking(&p.session_id, &p.cwd, p.path.as_deref(), &p.dest, p.overwrite)?;
                Ok(json!({ "dest": p.dest }))
            }
            // It starts agents without limits and answers their questions: only the app, which is the operator.
            m if m.starts_with("background.") && caller != crate::rpc_bridge::Caller::Operator => Err(format!("BadRequest: {m} is app-only")),
            m if m.starts_with("background.") => self.background_call(m, params),
            "schedules.list" => {
                let r = self.schedules.list()?;
                let mut v = to_value(&r)?;
                // The app is a client of muyad: when muyad itself holds the timers they are "the service".
                if v["runner"] == "here" {
                    v["runner"] = json!("service");
                }
                Ok(v)
            }
            "schedules.validate" => {
                let p: JobParams = parse(params)?;
                Ok(json!({ "folder": schedules::validate(&p.job)? }))
            }
            "schedules.save" => {
                let p: JobParams = parse(params)?;
                to_value(&self.schedules.save(p.job)?)
            }
            "schedules.set_enabled" => {
                let p: IdParams = parse(params)?;
                self.schedules.set_job_enabled(&p.id, p.enabled)?;
                Ok(Value::Null)
            }
            "schedules.delete" => {
                let p: IdParams = parse(params)?;
                self.schedules.delete_job(&p.id)?;
                Ok(Value::Null)
            }
            "schedules.runs" => {
                let p: IdParams = parse(params)?;
                to_value(&self.schedules.runs(&p.id)?)
            }
            "schedules.run_now" => {
                let p: IdParams = parse(params)?;
                self.schedules.run_now(&p.id)?;
                Ok(Value::Null)
            }
            "prefs.get" => {
                let mut v = to_value(&app_prefs::app_prefs_get())?;
                v["claudeCleanupDays"] = json!(claude_settings::claude_cleanup_days_get());
                Ok(v)
            }
            "prefs.set" => {
                let v: Value = parse(params)?;
                // Checked before anything is written: a rejected mode applies none of the request's keys.
                if let Some(model) = v.get("mcpSearchModel") {
                    if caller != crate::rpc_bridge::Caller::Operator {
                        return Err("BadRequest: model search settings are app-only".into());
                    }
                    if !model.is_null() && app_prefs::SearchModel::from_value(model.clone()).is_none() {
                        return Err("BadRequest: invalid mcpSearchModel".into());
                    }
                }
                if v.get("mcpToolMode").is_some_and(|m| !matches!(m.as_str(), Some("full" | "compact"))) {
                    return Err("BadRequest: mcpToolMode must be \"full\" or \"compact\"".to_string());
                }
                if v.get("mcpReplyFormat").is_some_and(|m| m.as_str().and_then(app_prefs::ReplyFormat::parse).is_none()) {
                    return Err("BadRequest: mcpReplyFormat must be \"toon\" or \"json\"".to_string());
                }
                const APP_KEYS: [&str; 5] = ["keepRunningInBackground", "claudeStatusInFooter", "mcpToolMode", "mcpSearchModel", "mcpReplyFormat"];
                if APP_KEYS.iter().any(|k| v.get(k).is_some()) {
                    app_prefs::app_prefs_update(|prefs| {
                        let mut cur = to_value(&*prefs)?;
                        for k in APP_KEYS {
                            if let Some(x) = v.get(k) {
                                cur[k] = x.clone();
                            }
                        }
                        *prefs = serde_json::from_value(cur).map_err(|e| format!("bad parameters: {e}"))?;
                        Ok(())
                    })?;
                }
                if let Some(days) = v.get("claudeCleanupDays").and_then(Value::as_u64) {
                    claude_settings::claude_cleanup_days_set(u32::try_from(days).map_err(|_| "cleanup days out of range".to_string())?)?;
                }
                let mut out = to_value(&app_prefs::app_prefs_get())?;
                out["claudeCleanupDays"] = json!(claude_settings::claude_cleanup_days_get());
                Ok(out)
            }
            "gateway.search_models" => {
                let v: Value = parse_or_default(params)?;
                run_async(async { Ok(muya_core::gateway::rerank::models(v["refresh"].as_bool().unwrap_or(false)).await) })
            }
            "gateway.search_status" => Ok(muya_core::gateway::rerank::status()),
            "gateway.search_test" => {
                let prefs = app_prefs::app_prefs_get();
                let model = prefs.mcp_search_model.ok_or("Select and save a model first.")?;
                run_async(async { Ok(muya_core::gateway::rerank::test(model).await) })
            }
            // No caller guard (D17): the card reads this next to a switch that saves through `prefs.set`.
            "gateway.audit_tail" => {
                let v: Value = parse_or_default(params)?;
                let limit = v.get("limit").and_then(Value::as_u64).unwrap_or(20).clamp(1, 100) as usize;
                let mut records = muya_core::gateway::audit::tail(&muya_core::gateway::audit::audit_dir(), limit, muya_core::gateway::audit::TAIL_BUDGET);
                if caller != crate::rpc_bridge::Caller::Operator {
                    records.retain(|r| !r["tool"].as_str().is_some_and(|t| t.starts_with("rule_")));
                }
                Ok(json!({ "records": records }))
            }
            "debug_log.get" => debuglog::debug_log_get(),
            "debug_log.set" => {
                let v: Value = parse(params)?;
                let enabled = v.get("enabled").and_then(Value::as_bool).ok_or("enabled is missing")?;
                let path = v.get("path").and_then(Value::as_str).unwrap_or("").to_string();
                debuglog::debug_log_set(enabled, path)?;
                debuglog::debug_log_get()
            }
            "migrate.run" => {
                let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
                Ok(match migrate::run(std::path::Path::new(&home)) {
                    migrate::Outcome::Migrated { keys } => json!({ "outcome": "migrated", "keys": keys }),
                    migrate::Outcome::AlreadyDone => json!({ "outcome": "already_done" }),
                    migrate::Outcome::NothingToMigrate => json!({ "outcome": "nothing_to_migrate" }),
                    migrate::Outcome::Unreadable(why) => json!({ "outcome": "unreadable", "reason": why }),
                })
            }
            "upgrade.status" => {
                // Also the app's probe for AC21: trying the link here is what makes an approved ptyd get adopted while
                // the onboarding screen polls, and `ptyd_linked` is how the app learns that it is still not approved.
                let m = self.muyad.upgrade().ok_or_else(|| "this muyad serves no sessions".to_string())?;
                // A handoff holds the link for up to 15 s: report it instead of waiting for it.
                let linked = if m.phase() == crate::Phase::Normal { m.probe_link() } else { m.is_linked() };
                let mut v = m.upgrade_status();
                v["ptyd_linked"] = json!(linked);
                Ok(v)
            }
            "folder_access.probe" => {
                let m = self.muyad.upgrade().ok_or_else(|| "this muyad serves no sessions".to_string())?;
                m.folder_access_probe(params, cancel)
            }
            "upgrade.begin" => self.muyad.upgrade().ok_or_else(|| "this muyad serves no sessions".to_string())?.upgrade_begin(),
            "sessions.annotate" => {
                let p: crate::registry::Annotate = serde_json::from_str(params).map_err(|e| format!("BadRequest: {e}"))?;
                self.on_muyad(|m| m.annotate(&p))
            }
            "sessions.registry" => self.on_muyad(|m| Ok(m.registry_wire())),
            "refresh.status" => self.on_muyad(|m| Ok(m.refresh_status())),
            "refresh.now" | "refresh.all" | "refresh.cancel" => {
                let p: Value = parse_or_default(params)?;
                let m = self.muyad.upgrade().ok_or("this muyad serves no sessions")?;
                match (method, p["uuid"].as_str()) {
                    ("refresh.all", _) => m.refresh_all(p["now"] == true),
                    ("refresh.cancel", None) => m.refresh_cancel_all(),
                    (_, None) => Err("BadRequest: uuid is required".into()),
                    ("refresh.now", Some(u)) => m.refresh_now(u, p["whenIdle"] == true),
                    (_, Some(u)) => m.refresh_cancel(u),
                }
            }
            "restore.status" => self.on_muyad(|m| Ok(m.restore_status())),
            "restore.begin" => self.muyad.upgrade().ok_or_else(|| "this muyad serves no sessions".to_string())?.restore_begin(false),
            "restore.now" => self.muyad.upgrade().ok_or_else(|| "this muyad serves no sessions".to_string())?.restore_begin(true),
            "sessions.close" => {
                let p: Value = parse_or_default(params)?;
                let uuid = p.get("uuid").and_then(Value::as_str).ok_or("BadRequest: uuid is required")?.to_owned();
                self.muyad.upgrade().ok_or_else(|| "this muyad serves no sessions".to_string())?.close_by_uuid(&uuid)
            }
            "ptyd.job_replaced" => self.on_muyad(|m| m.job_replaced().map(|()| json!({ "ok": true }))),
            "ptyd.request_replace" => {
                let p: Value = parse_or_default(params)?;
                if p.get("reason").and_then(Value::as_str) != Some("job_stale") {
                    return Err("reason must be \"job_stale\"".into());
                }
                self.on_muyad(|m| m.request_replace().map(|started| json!({ "started": started })))
            }
            #[cfg(feature = "test-hooks")]
            "debug.history" => {
                let p: Value = parse_or_default(params)?;
                let id = p.get("id").and_then(Value::as_u64).ok_or("id is required")?;
                let text = self.muyad.upgrade().and_then(|m| m.screen_text(id)).ok_or("no such session")?;
                let mut h = std::collections::hash_map::DefaultHasher::new();
                std::hash::Hash::hash(&text, &mut h);
                let tail = p.get("tail").and_then(Value::as_u64).map(|n| {
                    let all: Vec<&str> = text.lines().collect();
                    all[all.len().saturating_sub(n as usize)..].join("\n")
                });
                Ok(json!({ "lines": text.lines().count(), "hash": format!("{:016x}", std::hash::Hasher::finish(&h)), "tail": tail }))
            }
            #[cfg(feature = "test-hooks")]
            "debug.updater_exit" => self.muyad.upgrade().ok_or_else(|| "this muyad serves no sessions".to_string())?.planned_exit(),
            "upgrade.resume_plan" => self.on_muyad(|m| Ok(m.resume_plan())),
            "upgrade.resume_done" => self.on_muyad(|m| m.resume_done().map(|()| json!({ "ok": true })).map_err(|e| format!("could not forget the plan: {e}"))),
            // The operator's "Command" dialog: the broker's tracked delivery for several terminals at once.
            "sessions.send_command" => {
                let p: SendCommandParams = parse(params)?;
                let m = self.muyad.upgrade().ok_or("this muyad serves no sessions")?;
                let host = self.send_host.get_or_init(|| crate::broker_host::MuyadBrokerHost::new(m, self.schedules.clone()));
                let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("tokio runtime: {e}"))?;
                let results = rt.block_on(muya_core::broker::operator_send(host, &p.ids, &p.text))?;
                Ok(json!({ "results": results }))
            }
            // The last lines a session printed (works after the process exited: muyad keeps the terminal state until
            // the session is closed). The app shows them in the exit panel of a Claude tab that ended unexpectedly.
            "sessions.tail" => {
                let p: TailParams = parse(params)?;
                self.on_muyad(|m| {
                    let lines = m.screen_lines(p.id).ok_or("no such session")?;
                    Ok(json!({ "lines": crate::tail_lines(lines, p.lines.unwrap_or(20).clamp(1, 200)) }))
                })
            }
            // The other way round: a tab that is renamed in Muya gives its Claude the name.
            "sessions.name_claude" => {
                let p: NameClaudeParams = parse(params)?;
                self.muyad.upgrade().ok_or("this muyad serves no sessions")?.name_claude(p.id, &p.name)?;
                Ok(json!({ "ok": true }))
            }
            // The app's tab names follow a Claude `/rename` (classic parity): the user-given title of each live session.
            "sessions.titles" => {
                let p: TitlesParams = parse(params)?;
                to_value(&history::user_session_titles(&p.ids))
            }
            "agents.list" => {
                let p: AgentsParams = parse_or_default(params)?;
                to_value(&agents::list_agent_sessions_sync(Some(p.all))?)
            }
            "sessions.transcript" => {
                let p: TranscriptParams = parse(params)?;
                if p.session_id.is_empty() || p.session_id.contains(['/', '\\', '\0']) || p.session_id.contains("..") {
                    return Err("bad session id".into());
                }
                if !p.cwd.starts_with('/') {
                    return Err("cwd must be an absolute folder path".into());
                }
                let query = p.query.as_deref().map(str::trim).filter(|q| !q.is_empty());
                let mut text = sessions::read_transcript_tail(&p.cwd, &p.session_id, p.limit.clamp(1, 200), query)?;
                let truncated = text.len() > MAX_TRANSCRIPT;
                if truncated {
                    let mut cut = MAX_TRANSCRIPT;
                    while !text.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    text.truncate(cut);
                }
                Ok(json!({ "text": text, "truncated": truncated }))
            }
            "ssh.servers.list" => to_value(&ssh::ssh_list_servers()?),
            "ssh.servers.save" => {
                let v: Value = parse(params)?;
                let server: ssh::Server = serde_json::from_value(v.get("server").cloned().unwrap_or(Value::Null)).map_err(|e| format!("bad parameters: {e}"))?;
                Ok(json!({ "id": ssh::ssh_upsert_server(server)? }))
            }
            "ssh.servers.delete" => {
                let p: IdOnly = parse(params)?;
                ssh::ssh_remove_server(p.id)?;
                Ok(Value::Null)
            }
            "ssh.psmp.list" => to_value(&ssh::ssh_get_config()?.psmp_profiles),
            "ssh.psmp.save" => {
                let v: Value = parse(params)?;
                let profile: ssh::PsmpProfile = serde_json::from_value(v.get("profile").cloned().unwrap_or(Value::Null)).map_err(|e| format!("bad parameters: {e}"))?;
                Ok(json!({ "id": ssh::ssh_upsert_psmp_profile(profile)? }))
            }
            "ssh.psmp.delete" => {
                let p: IdOnly = parse(params)?;
                ssh::ssh_remove_psmp_profile(p.id)?;
                Ok(Value::Null)
            }
            "ssh.connect" => {
                // The daemon spawns `ssh` as a session and injects the stored / CyberArk password (classic ssh_pty_connect).
                let p: ConnectParams = parse(params)?;
                let muyad = self.muyad.upgrade().ok_or("daemon is shutting down")?;
                let cfg = ssh::load_config()?;
                let server = cfg.servers.iter().find(|s| s.id == p.id).ok_or("server not found")?.clone();
                if server.credential_source.kind == "local" && !credstore::credstore_status(&self.vault)?.unlocked {
                    return Err(LOCKED.into());
                }
                let secret = run_async(crate::ssh_connect::resolve_secret(&self.vault, &self.cyberark, &server)).map_err(|e| if e.contains("not logged on") { CYBERARK_LOGON.to_string() } else { e })?;
                let id = muyad.ssh_connect(&p.id, secret, p.cols, p.rows)?;
                Ok(json!({ "session": id }))
            }
            "ssh.cyberark.get" => to_value(&ssh::ssh_get_config()?.cyberark),
            "ssh.cyberark.set" => {
                let v: Value = parse(params)?;
                let config: ssh::CyberarkConfig = serde_json::from_value(v.get("config").cloned().unwrap_or(Value::Null)).map_err(|e| format!("bad parameters: {e}"))?;
                ssh::ssh_set_cyberark_config(config)?;
                Ok(Value::Null)
            }
            "cyberark.status" => Ok(json!({ "loggedOn": run_async(cyberark::cyberark_status(&self.cyberark))? })),
            "cyberark.logoff" => {
                run_async(cyberark::cyberark_logoff(&self.cyberark))?;
                Ok(Value::Null)
            }
            "cyberark.logon" | "cyberark.test" => {
                let v: Value = parse(params)?;
                let config: ssh::CyberarkConfig = serde_json::from_value(v.get("config").cloned().unwrap_or(Value::Null)).map_err(|e| format!("bad parameters: {e}"))?;
                let username = v.get("username").and_then(Value::as_str).unwrap_or_default().to_string();
                let master = zeroize::Zeroizing::new(v.get("master").and_then(Value::as_str).unwrap_or_default().to_string());
                if method == "cyberark.logon" {
                    run_async(cyberark::cyberark_logon(&self.cyberark, &self.vault, config, username, master.to_string()))?;
                    Ok(Value::Null)
                } else {
                    run_async(cyberark::cyberark_test_connection(&self.cyberark, &self.vault, config, username, master.to_string())).map(Value::String)
                }
            }
            "cyberark.accounts.search" => {
                // Listing accounts needs a CyberArk logon, and the logon needs a vault secret.
                let p: QueryParams = parse_or_default(params)?;
                let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("runtime: {e}"))?;
                match rt.block_on(cyberark::cyberark_list_accounts(&self.cyberark, Some(p.query))) {
                    Ok(list) => to_value(&list),
                    Err(e) if e.contains("not logged on") => Err(LOCKED.into()),
                    Err(e) => Err(e),
                }
            }
            "vault.lock" => rpc_agents::vault_lock(self.muyad.upgrade(), &self.vault, self.providers.as_deref()),
            // The status line of an open terminal.
            "statusline.session" => {
                let p: SidParams = parse(params)?;
                self.on_muyad(|m| Ok(m.status_of(p.sid).unwrap_or(Value::Null)))
            }
            "metrics.get" => self.on_muyad(|m| Ok(self.metrics.get(&m.session_sids()))),
            "vault.status" => {
                let s = credstore::credstore_status(&self.vault)?;
                // First, so that an ended change is already in `lastChange`.
                let changing = self.changing.now();
                let file = credstore::credstore_file_facts();
                let mut status = json!({
                    "initialized": s.initialized,
                    "unlocked": s.unlocked,
                    // Touch ID is offered only when it was turned on AND this Mac has the sealed key.
                    "biometricAvailable": credstore::credstore_biometric_available() && credstore::keychain_item_visible().unwrap_or(false),
                    "touchidReenableNeeded": credstore::touchid_reenable_needed(),
                    "saltDigest": file.salt_digest,
                    "earlierPassword": file.earlier_password,
                    "changing": changing,
                });
                // Its notes are for the one who changed the password, and what was put back is for the operator to check.
                if caller == crate::rpc_bridge::Caller::Operator {
                    status["lastChange"] = self.changing.last();
                    status["putBack"] = json!(credstore::put_back_labels(&self.vault));
                }
                Ok(status)
            }
            // The master password (or the Touch ID request) arrives over the owner-only, peer-checked daemon
            // socket and never leaves this process; the derived key is wiped on `vault.lock`.
            "vault.unlock" => self.vault_unlock(params),
            "vault.change_password" => crate::rpc_vault::change_password(&self.vault, &self.changing, params),
            // The app saw a mouse / key / scroll event (classic: "any interaction anywhere in Muya"): restart the idle clock.
            "vault.activity" => {
                self.idle.touch();
                Ok(Value::Null)
            }
            "vault.put_back_seen" => {
                let p: VaultNamesParams = crate::rpc_vault::parse(params)?;
                credstore::put_back_seen(&self.vault, &p.names).map(|()| Value::Null)
            }
            "vault.init" => {
                let p: VaultMasterParams = crate::rpc_vault::parse(params)?;
                let master = zeroize::Zeroizing::new(p.master);
                if master.trim().is_empty() {
                    return Err("Choose a master password.".into());
                }
                if credstore::credstore_status(&self.vault)?.initialized {
                    return Err("A password store already exists — unlock it with its master password.".into());
                }
                run_async(credstore::credstore_init(master.to_string(), &self.vault))?;
                if let Some(app) = self.muyad.upgrade() {
                    if let Some(gateway) = app.gateway() {
                        gateway.vault_unlocked();
                    }
                }
                if let Some(providers) = &self.providers {
                    providers.unlocked();
                }
                self.idle.touch();
                self.tell_unlocked();
                Ok(Value::Null)
            }
            "vault.touchid.enable" => {
                // Without an enclave key: the one this Mac has already.
                let new = match params.trim() {
                    "" | "{}" | "null" => None,
                    _ => Some(crate::rpc_vault::parse(params)?),
                };
                credstore::credstore_enable_biometric_unlock(new, &self.vault).map_err(touchid_error)?;
                Ok(Value::Null)
            }
            // What the app asks the Secure Enclave: that call shows the Touch ID prompt.
            "vault.touchid.request" => serde_json::to_value(credstore::credstore_touchid_request().map_err(touchid_error)?).map_err(|e| e.to_string()),
            "vault.touchid.disable" => {
                credstore::credstore_disable_biometric_unlock()?;
                Ok(Value::Null)
            }
            "vault.list" => match credstore::list_meta(&self.vault) {
                Ok(list) => to_value(&list),
                Err(_) => Err(LOCKED.into()),
            },
            "vault.add" => {
                let p: VaultAddParams = crate::rpc_vault::parse(params)?;
                let secret = zeroize::Zeroizing::new(p.secret);
                if !credstore::valid_secret_kind(&p.secret_kind) {
                    return Err("unknown secret kind".into());
                }
                credstore::add_credential(&self.vault, p.label, p.description, p.secret_kind, secret.to_string())
                    .map_err(locked_or)
                    .and_then(|m| {
                        // The agent-facing add has no username/group; the Password Store form does.
                        if p.username.is_empty() && p.group.is_empty() {
                            return to_value(&m);
                        }
                        credstore::credstore_cred_upsert(
                            credstore::CredInput {
                                id: Some(m.id.clone()),
                                label: m.label.clone(),
                                username: p.username.clone(),
                                secret_kind: m.secret_kind.clone(),
                                secret: zeroize::Zeroizing::new(secret.to_string()),
                                description: m.description.clone(),
                                group: p.group.clone(),
                                key_passphrase: None,
                            },
                            &self.vault,
                        )
                        .map_err(locked_or)?;
                        to_value(&credstore::CredMeta { username: p.username, group: p.group, ..m })
                    })
            }
            // The operator's own Password Store tab (eye / edit / delete), as in classic. The reveal goes to the
            // app over this socket only; agents never get a value (their broker returns placeholders).
            "vault.reveal" => {
                let p: VaultIdParams = crate::rpc_vault::parse(params)?;
                credstore::reveal_cred(&self.vault, &p.id).map(Value::String).map_err(locked_or)
            }
            "vault.save" => {
                let p: VaultSaveParams = crate::rpc_vault::parse(params)?;
                if p.label.trim().is_empty() {
                    return Err("a name is required".into());
                }
                credstore::credstore_cred_upsert(
                    credstore::CredInput {
                        id: p.id,
                        label: p.label.trim().to_string(),
                        username: p.username,
                        secret_kind: p.secret_kind,
                        secret: zeroize::Zeroizing::new(p.secret),
                        description: p.description,
                        group: p.group.trim().to_string(),
                        key_passphrase: None,
                    },
                    &self.vault,
                )
                .map(Value::String)
                .map_err(locked_or)
            }
            // Classic's "Export encrypted store backup": a copy of the sealed file (still needs the master password).
            "vault.export_backup" => {
                let p: VaultDestParams = crate::rpc_vault::parse(params)?;
                credstore::credstore_export(p.dest).map(|_| Value::Null)
            }
            // Classic's "Export master password" on the create screen: the typed master as plain text in the picked file
            // (0600), by explicit operator request. The value is never logged and never leaves this process otherwise.
            "vault.export_master" => {
                let p: VaultExportMasterParams = crate::rpc_vault::parse(params)?;
                let master = zeroize::Zeroizing::new(p.master);
                credstore::credstore_export_master(p.dest, master.to_string()).map(|_| Value::Null)
            }
            // Classic's per-card Export: the secret written as plain text to the file the operator picked (0600).
            "vault.export_cred" => {
                let p: VaultExportCredParams = crate::rpc_vault::parse(params)?;
                credstore::credstore_export_cred(p.id, p.dest, &self.vault).map(|_| Value::Null).map_err(locked_or)
            }
            "vault.import_key" => {
                let p: VaultImportParams = crate::rpc_vault::parse(params)?;
                credstore::credstore_import_key(p.label, p.username, p.src_path, &self.vault).map(Value::String).map_err(locked_or)
            }
            "vault.import_secret" => {
                let p: VaultImportParams = crate::rpc_vault::parse(params)?;
                credstore::credstore_import_secret(p.label, p.username, p.secret_kind, p.description, p.group, p.src_path, &self.vault).map(Value::String).map_err(locked_or)
            }
            "vault.remove" => {
                let p: VaultIdParams = crate::rpc_vault::parse(params)?;
                credstore::credstore_cred_remove(p.id, &self.vault).map(|_| Value::Null).map_err(locked_or)
            }
            "vault.update" => {
                let p: VaultUpdateParams = crate::rpc_vault::parse(params)?;
                let secret = zeroize::Zeroizing::new(p.secret);
                credstore::update_credential(&self.vault, &p.reference, secret.to_string()).map_err(locked_or).and_then(|m| to_value(&m))
            }
            "workspace.set_roots" => {
                let v: Value = parse(params)?;
                let roots: Vec<String> = serde_json::from_value(v.get("roots").cloned().unwrap_or(Value::Null)).map_err(|e| format!("bad parameters: {e}"))?;
                if roots.len() > 512 || roots.iter().any(|r| !r.starts_with('/')) {
                    return Err("roots must be at most 512 absolute paths".into());
                }
                workspace_roots::set_workspace_roots(roots)?;
                Ok(Value::Null)
            }
            "git.status" => {
                let p: CwdParams = parse(params)?;
                git::status(&self.guard(&p.cwd, cancel)?, cancel)
            }
            "git.diff" => {
                let p: DiffParams = parse(params)?;
                git::diff(&self.guard(&p.cwd, cancel)?, p.path.as_deref(), p.staged, cancel)
            }
            "git.worktrees" => {
                let p: CwdParams = parse(params)?;
                git::worktrees(&self.guard(&p.cwd, cancel)?, cancel)
            }
            "git.branches" => {
                let p: CwdParams = parse(params)?;
                git::branches(&self.guard(&p.cwd, cancel)?)
            }
            "git.log" => {
                let p: LogParams = parse(params)?;
                git::log(&self.guard(&p.cwd, cancel)?, p.limit, p.skip, cancel)
            }
            "plan.list" => {
                let p: CwdParams = parse(params)?;
                git::plan_list(&self.guard(&p.cwd, cancel)?)
            }
            "plan.set_status" => {
                let p: PlanStatusParams = parse(params)?;
                git::plan_set_status(&self.guard(&p.cwd, cancel)?, &p.slug, &p.status)
            }
            // Destructive (push / merge / delete): an operator decision, not part of this build.
            "queue.run" => Err(QUEUE_OFF.into()),
            other => match git::call_p6(other, params, &|d| self.guard(d, cancel)).or_else(|| rpc_agents::call(other, params, |p| parse_or_default::<Value>(p)))
                .or_else(|| crate::rpc_resources::call(other, params, &|d| self.guard(d, cancel)))
                .or_else(|| crate::rpc_term_history::call(other, params))
                .or_else(|| crate::rpc_vault_notes::call(other, params))
                .or_else(|| crate::switchover_host::call(other, params, &self.muyad)) {
                Some(r) => r,
                None => Err(format!("unknown method '{other}'")),
            },
        }
    }
}

/// The app's list carries the start of each reply; the whole one is asked for with `background.get` when a card is opened.
fn brief_agent(mut agent: Value) -> Value {
    if let Some(reply) = agent["lastReply"].as_str() {
        let (length, start) = (reply.chars().count(), reply.chars().take(300).collect::<String>());
        agent["lastReply"] = json!(start);
        agent["replyLength"] = json!(length);
    }
    agent
}

#[cfg(test)]
mod operator_only_tests {
    #[test]
    fn the_agent_list_carries_the_start_of_a_reply_and_its_length() {
        let long = super::brief_agent(serde_json::json!({"id": "a", "lastReply": "é".repeat(5000)}));
        assert_eq!((long["lastReply"].as_str().unwrap().chars().count(), long["replyLength"].as_u64()), (300, Some(5000)));
        let short = super::brief_agent(serde_json::json!({"lastReply": "done"}));
        assert_eq!((short["lastReply"].as_str(), short["replyLength"].as_u64()), (Some("done"), Some(4)));
    }

    use super::*;

    #[test]
    fn an_agent_caller_is_refused_every_vault_read_write_export_and_import() {
        let rpc = Rpc::new(schedules::ScheduleState::client());
        let cancel = AtomicBool::new(false);
        for m in ["vault.reveal", "vault.save", "vault.remove", "vault.add", "vault.update", "vault.export_backup", "vault.export_master", "vault.export_cred", "vault.import_key", "vault.import_secret"] {
            let e = rpc.call_as(crate::rpc_bridge::Caller::Agent, m, "{}", &cancel).unwrap_err();
            assert!(e.contains("operator-only"), "{m}: {e}");
            // the operator's own connection is not refused for that reason (it fails on its parameters instead)
            let e = rpc.call_as(crate::rpc_bridge::Caller::Operator, m, "{}", &cancel).unwrap_err();
            assert!(!e.contains("operator-only"), "{m}: {e}");
        }
        // Without the operator's half: some of these work without parameters, and a unit test has no home of its own.
        for m in ["vault.change_password", "vault.init", "vault.unlock", "vault.lock", "vault.activity", "vault.put_back_seen", "vault.touchid.enable", "vault.touchid.disable", "vault.touchid.request"] {
            let e = rpc.call_as(crate::rpc_bridge::Caller::Agent, m, "{}", &cancel).unwrap_err();
            assert!(e.contains("operator-only"), "{m}: {e}");
        }
        assert!(!vault_operator_only("vault.list") && !vault_operator_only("vault.status"));
    }

    // Only with test-hooks: a build with them refuses the account's home and has no Keychain.
    #[cfg(feature = "test-hooks")]
    #[test]
    fn only_the_operator_sees_the_last_change_in_the_vault_status() {
        // `HOME` counts for the whole process, so the check runs in one of its own.
        const INSIDE: &str = "MUYA_TEST_LAST_CHANGE";
        if std::env::var_os(INSIDE).is_none() {
            let home = tempfile::tempdir().unwrap();
            let me = "rpc::operator_only_tests::only_the_operator_sees_the_last_change_in_the_vault_status";
            let out = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", me]).env("HOME", home.path()).env(INSIDE, "1").output().unwrap();
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
            return;
        }
        let rpc = Rpc::new(schedules::ScheduleState::client());
        let status = |caller| rpc.call_as(caller, "vault.status", "{}", &AtomicBool::new(false)).unwrap();
        let mine = status(crate::rpc_bridge::Caller::Operator);
        assert!(mine.get("lastChange").is_some() && mine.get("putBack").is_some());
        let other = status(crate::rpc_bridge::Caller::Agent);
        assert!(other.get("lastChange").is_none() && other.get("putBack").is_none() && other["changing"] == false, "{other}");
    }

    #[test]
    fn an_agent_caller_cannot_read_or_change_tool_policies_or_answer_an_approval() {
        let rpc = Rpc::new(schedules::ScheduleState::client());
        let cancel = AtomicBool::new(false);
        for m in ["gateway.server_search_inside", "gateway.inner_policy_save", "gateway.tool_policies", "gateway.tool_policy_save", "gateway.tool_policy_reset", "gateway.tool_test", "gateway.calls_pending", "gateway.call_decide", "background.answer", "background.tools_approve", "background.tools_reject", "background.start", "background.list", "background.crews", "background.crew.run"] {
            let e = rpc.call_as(crate::rpc_bridge::Caller::Agent, m, "{}", &cancel).unwrap_err();
            assert_eq!(e, format!("BadRequest: {m} is app-only"));
            let e = rpc.call_as(crate::rpc_bridge::Caller::Operator, m, "{}", &cancel).unwrap_err();
            assert!(!e.contains("app-only"), "{m}: {e}");
        }
    }

    /// The answers of these hold what was said as it is; for agents it is masked and scoped by the tools of the broker.
    #[test]
    fn an_agent_caller_is_refused_what_the_page_does_with_histories() {
        let rpc = Rpc::new(schedules::ScheduleState::client());
        let cancel = AtomicBool::new(false);
        for m in ["sessions.tail", "sessions.send_command", "sessions.search", "sessions.around", "sessions.history", "sessions.export", "sessions.transcript", "sessions.archive", "sessions.archived", "sessions.restore"] {
            let e = rpc.call_as(crate::rpc_bridge::Caller::Agent, m, r#"{"agents":[]}"#, &cancel).unwrap_err();
            assert_eq!(e, format!("BadRequest: {m} is app-only"));
            // These two take anything and would read the real histories; tests/rpc.rs asks them as the app.
            if !matches!(m, "sessions.history" | "sessions.archived") {
                let e = rpc.call_as(crate::rpc_bridge::Caller::Operator, m, "[1]", &cancel).unwrap_err();
                assert!(!e.contains("app-only"), "{m}: {e}");
            }
        }
    }

    #[test]
    fn an_agent_caller_is_refused_the_model_providers_and_a_single_agent() {
        let rpc = Rpc::new(schedules::ScheduleState::client());
        let cancel = AtomicBool::new(false);
        let calls = [
            "background.get", "background.config.get", "background.config.defaultTools", "background.config.import", "background.config.save", "background.config.approve",
            "background.config.remove", "background.config.enable", "background.config.setDefault", "background.config.place",
            "background.config.reject", "background.config.endAccess", "background.config.claudeSignIn", "background.config.test",
            "background.config.models", "background.config.check", "background.config.agentsAdd", "background.config.share", "background.config.testCancel", "background.config.testStatus",
        ];
        // A call that is added must be added above.
        let routed = include_str!("rpc.rs").lines().filter_map(|l| l.trim().strip_prefix('"')?.split_once("\" =>").map(|(m, _)| m));
        for m in routed.filter(|m| m.starts_with("background.config.")) {
            assert!(calls.contains(&m), "{m} is not in this test");
        }
        for m in calls {
            let e = rpc.call_as(crate::rpc_bridge::Caller::Agent, m, "{}", &cancel).unwrap_err();
            assert_eq!(e, format!("BadRequest: {m} is app-only"));
            let e = rpc.call_as(crate::rpc_bridge::Caller::Operator, m, "{}", &cancel).unwrap_err();
            assert!(!e.contains("app-only"), "{m}: {e}");
        }
    }
}
