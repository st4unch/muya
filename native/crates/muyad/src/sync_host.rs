//! The notes-vault sync host (plan P2 task 8): one actor owns every decision, jobs run one at a time.
//! With sync off nothing here binds a socket, watches a folder or touches the vault (AC1).

use crate::bridge_host::MuyadBridgeHost;
use crate::sync_net::{hex, learnable, private, BiStream, BoxFuture, Handler, Members, NetOptions, SyncNet, MAX_ADDRS};
use crate::Muyad;
use iroh::SecretKey;
use muya_core::bridge_host::BridgeHost;
use muya_core::bridge_remote::{bridge_list_peers, identity_seed, set_peer_vault_sync, sync_members, SyncMember};
use muya_core::gateway::audit;
use muya_core::vault_sync::config::{vault_sync_dir, Mode, Network, SyncConfig, VaultBinding};
use muya_core::vault_sync::group::{begin_claim, finish_claim, is_active, GroupState};
use muya_core::vault_sync::manifest::Manifest;
use muya_core::vault_sync::serve::{hello, send_changed, send_claim, send_pull_now, serve_request, Local, Served, StreamTransport, SCAN_TTL};
use muya_core::vault_sync::watch::{watch, VaultWatch};
use muya_core::vault_sync::wire::{write_response, Request, Response, PROTO};
use chrono::Utc;
use muya_core::vault_sync::{local_manifest, sync_round, Limits, RelPath, Report, SyncError, SyncState};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

/// A request from the app waits at most this long for the actor.
const ASK_TIMEOUT: Duration = Duration::from_secs(60);
/// A peer that cannot be reached is tried again after `tick * 2^fails`, never later than this.
const MAX_BACKOFF: Duration = Duration::from_secs(300);
const CONFLICT_MARK: &str = " (conflict ";
const MAX_LISTED_CONFLICTS: usize = 200;
const MAX_PEER_TEXT: usize = 64;
/// An audit line for a turned-away peer: one per peer and event per minute, for at most this many peers at a time.
const AUDIT_EVERY: Duration = Duration::from_secs(60);
const AUDIT_KEYS: usize = 256;
/// One member's dial and request in a fan-out; the connect alone may take 15 s.
const PEER_TIMEOUT: Duration = Duration::from_secs(25);
/// What a peer answers while its endpoint is bound but its handler is not ready.
const STARTING: &str = "starting";

pub type Fingerprint = BTreeMap<RelPath, String>;

#[derive(Debug, Clone)]
pub struct Timing {
    /// Quiet time after a vault change before the watcher reports it (2 s in production).
    pub debounce: Duration,
    /// How often the host looks at the vault binding, due rounds and lost connections.
    pub tick: Duration,
    /// A full round at least this often in realtime mode: file-system events can be missed.
    pub rescan: Duration,
    /// How long one scan of the vault answers the peers' requests.
    pub scan_ttl: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing { debounce: Duration::from_secs(2), tick: Duration::from_secs(15), rescan: Duration::from_secs(30 * 60), scan_ttl: SCAN_TTL }
    }
}

/// A paired Mac as the bridge knows it.
#[derive(Debug, Clone)]
pub struct DirPeer {
    pub spki_hash: String,
    pub label: String,
    pub in_group: bool,
}

/// Where the host gets keys and membership: the bridge registry in production, a fake in tests.
pub trait Directory: Send + Sync + 'static {
    fn seed(&self) -> BoxFuture<'_, Result<Zeroizing<[u8; 32]>, String>>;
    /// Members whose stored key matches their pinned certificate, read live on every call.
    fn members(&self) -> BoxFuture<'_, Vec<SyncMember>>;
    fn peers(&self) -> BoxFuture<'_, Vec<DirPeer>>;
    fn set_vault_sync(&self, spki_hash: &str, on: bool) -> BoxFuture<'_, Result<(), String>>;
}

struct BridgeDirectory(MuyadBridgeHost);

impl Directory for BridgeDirectory {
    fn seed(&self) -> BoxFuture<'_, Result<Zeroizing<[u8; 32]>, String>> {
        Box::pin(async move {
            let (id, _) = self.0.remote_state().ensure_initialized().await?;
            identity_seed(&id).map(Zeroizing::new)
        })
    }
    fn members(&self) -> BoxFuture<'_, Vec<SyncMember>> {
        Box::pin(sync_members(self.0.remote_state()))
    }
    fn peers(&self) -> BoxFuture<'_, Vec<DirPeer>> {
        Box::pin(async move {
            let peers = bridge_list_peers(self.0.remote_state()).await.unwrap_or_default();
            peers.into_iter().map(|p| DirPeer { spki_hash: p.spki_hash, label: p.label, in_group: p.vault_sync }).collect()
        })
    }
    fn set_vault_sync(&self, spki_hash: &str, on: bool) -> BoxFuture<'_, Result<(), String>> {
        let spki = spki_hash.to_string();
        Box::pin(async move { set_peer_vault_sync(self.0.remote_state(), &spki, on).await })
    }
}

/// Everything outside the host that a test must be able to replace (and that production reads from `HOME`).
pub struct Env {
    pub sync_dir: PathBuf,
    pub audit_dir: PathBuf,
    pub directory: Arc<dyn Directory>,
    /// The folder notes use right now; `None` when no vault resolves.
    pub vault_path: Arc<dyn Fn() -> Option<String> + Send + Sync>,
    /// Called after every state change; its failure is its own business (the status stays queryable).
    pub emit: Arc<dyn Fn() + Send + Sync>,
    pub timing: Timing,
    /// Fixed local bind address (tests pin loopback); `None` = the system picks.
    pub bind: Option<SocketAddr>,
    /// mDNS service name for Local mode (`None` = no LAN discovery). Unit-test harnesses use `None` to stay off the shared multicast group.
    pub mdns: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum HostState {
    Off,
    NoVault,
    Idle,
    Syncing,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Conn {
    Offline,
    Direct,
    Relayed,
    Refused(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ReportSummary {
    pub taken: usize,
    pub deleted: usize,
    pub merged: usize,
    pub conflicts: usize,
    pub failed: usize,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceStatus {
    pub spki_hash: String,
    pub label: String,
    pub in_group: bool,
    pub connection: Conn,
    pub needs_delete_confirm: Option<usize>,
    pub last_report: Option<ReportSummary>,
    /// Why the last attempt to reach or sync with this device failed (never note names or text).
    pub last_error: Option<String>,
    /// Dial addresses the operator typed, in stored order; never the learned ones.
    pub addrs: Vec<String>,
}

/// Counts only; they show what the host did without anyone reading the audit log.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Stats {
    pub rounds: u64,
    pub claims_sent: u64,
    pub changed_sent: u64,
    pub changed_received: u64,
    pub pull_now_received: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncStatus {
    pub enabled: bool,
    pub mode: Mode,
    pub network: Option<Network>,
    /// The configured switch; discovery is running only when `lan_discovery_running` too (it can fail to start).
    pub lan_discovery: bool,
    pub lan_discovery_running: bool,
    pub device_label: String,
    pub state: HostState,
    /// Label of the active device; `None` when nobody has claimed.
    pub active: Option<String>,
    pub this_is_active: bool,
    pub claim_confirmed: bool,
    pub last_sync_ms: Option<i64>,
    pub devices: Vec<DeviceStatus>,
    pub conflicts: Vec<String>,
    pub local_addrs: Vec<String>,
    /// The folder this device is bound to; `None` until a vault has been bound.
    pub vault_path: Option<String>,
    pub stats: Stats,
}

/// Interval mode: is the next round due? `last_ms == 0` means never synced. Realtime and manual never ask.
pub fn next_interval_due(mode: Mode, last_ms: i64, now_ms: i64) -> bool {
    match mode {
        Mode::Interval(minutes) => last_ms <= 0 || now_ms.saturating_sub(last_ms) >= i64::from(minutes) * 60_000,
        Mode::Realtime | Mode::Manual => false,
    }
}

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PeerInfo {
    /// The peer's vault id from its first successful `hello` (P2-5).
    pub vault_id: Option<String>,
    /// Set when a later `hello` named another vault: no sync with this peer until the operator switches it off and on.
    pub vault_mismatch: bool,
    /// Typed by the operator (`set_device`); only the operator changes it.
    pub addrs: Vec<String>,
    /// Told to us by the peer in its `hello`; never overwrites `addrs`.
    pub learned: Vec<String>,
}

pub struct PeerBook {
    dir: PathBuf,
    peers: HashMap<String, PeerInfo>,
}

fn addr_ok(a: &str) -> Option<String> {
    let sa: SocketAddr = a.parse().ok().filter(|_| a.len() <= 64)?;
    (!sa.ip().is_unspecified() && !sa.ip().is_multicast() && sa.port() != 0).then(|| a.to_string())
}

/// The mDNS service name to use, or `None`: discovery runs only when sync is on in Local mode and the operator asked for it.
fn lan_service(env_mdns: &Option<String>, cfg: &SyncConfig) -> Option<String> {
    env_mdns.clone().filter(|_| cfg.enabled && cfg.network == Some(Network::Local) && cfg.lan_discovery)
}

/// Addresses learned from a peer: the usable ones, at most `MAX_ADDRS`, without repeats.
pub fn clean_addrs(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for a in raw.iter().filter_map(|a| addr_ok(a)).filter(|a| learnable(a)) {
        if !out.contains(&a) && out.len() < MAX_ADDRS {
            out.push(a);
        }
    }
    out
}

/// Addresses the operator typed: anything unusable is an error, not silently dropped.
pub fn check_addrs(raw: &[String]) -> Result<Vec<String>, String> {
    if raw.len() > MAX_ADDRS {
        return Err(format!("at most {MAX_ADDRS} addresses per device"));
    }
    raw.iter().map(|a| addr_ok(a).ok_or_else(|| format!("{a:?} is not a usable ip:port address"))).collect()
}

impl PeerBook {
    pub fn load(dir: &Path) -> PeerBook {
        let peers = std::fs::read(dir.join("peers.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        PeerBook { dir: dir.to_path_buf(), peers }
    }

    fn save(&self) {
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&self.dir)?;
            let tmp = self.dir.join("peers.json.tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(&self.peers)?)?;
            std::fs::rename(&tmp, self.dir.join("peers.json"))
        };
        // Losing this write only means the next hello teaches us the same facts again.
        let _ = write();
    }

    pub fn get(&self, spki: &str) -> PeerInfo {
        self.peers.get(spki).cloned().unwrap_or_default()
    }

    /// Where to dial a peer: the operator's addresses first, then the ones it told us (private ranges only in LAN mode), at most `MAX_ADDRS`.
    pub fn dial_addrs(&self, spki: &str, lan_only: bool) -> Vec<String> {
        let info = self.get(spki);
        let mut out = info.addrs;
        // Filtered again here: a peers.json written before the rule may still hold such addresses.
        for a in info.learned.into_iter().filter(|a| learnable(a) && (!lan_only || private(a))) {
            if !out.contains(&a) {
                out.push(a);
            }
        }
        out.truncate(MAX_ADDRS);
        out
    }

    pub fn blocked(&self, spki: &str) -> bool {
        self.peers.get(spki).is_some_and(|p| p.vault_mismatch)
    }

    /// Remembers what a `hello` told us. A vault id that differs from the remembered one blocks the peer (P2-5).
    /// The file is written only when something changed: a peer that says hello in a loop costs no disk writes.
    pub fn learn(&mut self, spki: &str, vault_id: &str, addrs: &[String]) -> Result<(), String> {
        let info = self.peers.entry(spki.to_string()).or_default();
        if info.vault_mismatch {
            return Err("the peer's vault changed".into());
        }
        let mut changed = false;
        match &info.vault_id {
            Some(known) if known != vault_id => {
                info.vault_mismatch = true;
                self.save();
                return Err("the peer is syncing a different vault than before".into());
            }
            Some(_) => {}
            None => {
                info.vault_id = Some(vault_id.to_string());
                changed = true;
            }
        }
        let learned = clean_addrs(addrs);
        if !learned.is_empty() && info.learned != learned {
            info.learned = learned;
            changed = true;
        }
        if changed {
            self.save();
        }
        Ok(())
    }

    /// The operator's addresses for a device; a peer's `hello` never reaches this list.
    pub fn set_addrs(&mut self, spki: &str, addrs: Vec<String>) {
        let info = self.peers.entry(spki.to_string()).or_default();
        if info.addrs != addrs {
            info.addrs = addrs;
            self.save();
        }
    }

    /// Switching a device off and on again forgets its vault id and any block.
    pub fn reset(&mut self, spki: &str) {
        let Some(p) = self.peers.get_mut(spki) else { return };
        if p.vault_id.is_some() || p.vault_mismatch {
            p.vault_id = None;
            p.vault_mismatch = false;
            self.save();
        }
    }
}

type Reply<T> = mpsc::Sender<Result<T, String>>;

enum Cmd {
    SetConfig(SyncConfig, Reply<()>),
    SetDevice { spki: String, on: bool, addrs: Option<Vec<String>>, reply: Reply<()> },
    SyncNow(Reply<()>),
    ConfirmDeletes(String, usize, Reply<()>),
    AppActive,
    /// The watcher saw a change in the vault.
    LocalChange,
    /// The serving side has something for the actor (a `changed`, or a hello or claim the status should show); see `Inbox`.
    Wake,
    Done(Done),
    Tick,
}

struct Shared {
    status: SyncStatus,
    config: SyncConfig,
}

struct Inner {
    /// Owns the actor and its jobs; dropping the host ends them.
    _rt: tokio::runtime::Runtime,
    tx: UnboundedSender<Cmd>,
    shared: Arc<Mutex<Shared>>,
}

#[derive(Clone)]
pub struct SyncHost(Arc<Inner>);

impl SyncHost {
    pub fn spawn(muyad: Weak<Muyad>, bridge: MuyadBridgeHost) -> Result<SyncHost, String> {
        let emit: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(m) = muyad.upgrade() {
                let _ = m.emit_event("notes-sync-changed", &Value::Null);
            }
        });
        SyncHost::start(Env {
            sync_dir: vault_sync_dir(),
            audit_dir: audit::audit_dir(),
            directory: Arc::new(BridgeDirectory(bridge)),
            vault_path: Arc::new(muya_core::vault::resolved_vault_path),
            emit,
            timing: Timing::default(),
            bind: None,
            mdns: Some(crate::sync_net::MDNS_SERVICE.to_string()),
        })
    }

    pub fn start(env: Env) -> Result<SyncHost, String> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("vault-sync")
            .enable_all()
            .build()
            .map_err(|e| format!("tokio runtime: {e}"))?;
        let (tx, rx) = unbounded_channel();
        let config = SyncConfig::load(&env.sync_dir);
        let shared = Arc::new(Mutex::new(Shared { status: blank_status(&config), config: config.clone() }));
        let actor = Actor::new(Arc::new(env), tx.clone(), shared.clone(), config);
        rt.spawn(actor.run(rx));
        Ok(SyncHost(Arc::new(Inner { _rt: rt, tx, shared })))
    }

    fn ask<T>(&self, make: impl FnOnce(Reply<T>) -> Cmd) -> Result<T, String> {
        let (reply, answer) = mpsc::channel();
        self.0.tx.send(make(reply)).map_err(|_| "the sync host has stopped".to_string())?;
        answer.recv_timeout(ASK_TIMEOUT).map_err(|_| "the sync host did not answer".to_string())?
    }

    pub fn status(&self) -> SyncStatus {
        self.0.shared.lock().unwrap_or_else(|e| e.into_inner()).status.clone()
    }

    pub fn config(&self) -> SyncConfig {
        self.0.shared.lock().unwrap_or_else(|e| e.into_inner()).config.clone()
    }

    /// The conflict copies in the vault, from the last scan.
    pub fn conflicts(&self) -> Vec<String> {
        self.status().conflicts
    }

    /// Validates, saves and applies. The vault binding (`vault_id`, `vault_path`) is never taken from the caller.
    pub fn set_config(&self, cfg: SyncConfig) -> Result<(), String> {
        self.ask(|r| Cmd::SetConfig(cfg, r))
    }

    pub fn set_device(&self, spki_hash: &str, on: bool, addrs: Option<Vec<String>>) -> Result<(), String> {
        self.ask(|reply| Cmd::SetDevice { spki: spki_hash.to_string(), on, addrs, reply })
    }

    pub fn sync_now(&self) -> Result<(), String> {
        self.ask(Cmd::SyncNow)
    }

    /// `count` is the number of deletes the operator saw in the status.
    pub fn confirm_deletes(&self, spki_hash: &str, count: usize) -> Result<(), String> {
        self.ask(|r| Cmd::ConfirmDeletes(spki_hash.to_string(), count, r))
    }

    /// Muya came to the front: claim the active role (a no-op when this Mac already holds it or sync is off).
    pub fn app_active(&self) {
        let _ = self.0.tx.send(Cmd::AppActive);
    }
}

fn blank_status(cfg: &SyncConfig) -> SyncStatus {
    SyncStatus {
        enabled: cfg.enabled,
        mode: cfg.mode,
        network: cfg.network,
        lan_discovery: cfg.lan_discovery,
        lan_discovery_running: false,
        device_label: cfg.device_label.clone(),
        state: HostState::Off,
        active: None,
        this_is_active: false,
        claim_confirmed: false,
        last_sync_ms: None,
        devices: Vec::new(),
        conflicts: Vec::new(),
        local_addrs: Vec::new(),
        vault_path: None,
        stats: Stats::default(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Job {
    /// `allow_mass`: the delete count the operator confirmed; the round holds again if the peer now asks for more.
    Round { spki: String, allow_mass: Option<usize> },
    /// Pull from every member, then claim the active role; `announce` also tells them to pull from us.
    Claim { announce: bool },
    /// Tell members to pull from us. `pull_now` is Sync now: it asks whatever their mode, backoff included.
    Notify { pull_now: bool },
}

impl Job {
    /// The answer for a job that panicked.
    fn crashed(&self) -> Done {
        let rounds = match self {
            Job::Round { spki, .. } => vec![(spki.clone(), RoundOut::Failed("the sync job crashed".into()))],
            Job::Claim { .. } | Job::Notify { .. } => Vec::new(),
        };
        Done { rounds, wrote: Vec::new(), claimed: false }
    }
}

#[derive(Debug)]
enum RoundOut {
    Ok(ReportSummary),
    MassDelete(usize),
    Refused(String),
    Unreachable(String),
    Failed(String),
    NotMember,
}

struct Done {
    rounds: Vec<(String, RoundOut)>,
    /// What the rounds wrote into the vault (not what the user wrote), whether or not they finished.
    wrote: Vec<Written>,
    claimed: bool,
}

/// A path a round wrote (`Some(hash)`) or deleted (`None`).
type Written = (RelPath, Option<String>);

/// Folds what sync itself wrote into `known`. Anything else that differs is a user's edit and must still be noticed:
/// the host never diffs the vault around a round, which could swallow an edit made in between.
fn fold_known(known: &mut Fingerprint, wrote: &[Written]) {
    for (p, hash) in wrote {
        match hash {
            Some(h) => {
                known.insert(p.clone(), h.clone());
            }
            None => {
                known.remove(p);
            }
        }
    }
}

/// How the host reads the engine's answer; a round that stopped after writing still reports what it wrote.
fn classify(res: Result<Report, SyncError>) -> (RoundOut, Vec<Written>) {
    match res {
        Ok(r) => {
            let summary = ReportSummary { taken: r.taken, deleted: r.deleted, merged: r.merged, conflicts: r.conflicts.len(), failed: r.failed.len(), at_ms: now_ms() };
            (RoundOut::Ok(summary), r.wrote)
        }
        Err(SyncError::Interrupted { wrote, cause }) => (classify(Err(*cause)).0, wrote),
        Err(SyncError::MassDelete { count, .. }) => (RoundOut::MassDelete(count), Vec::new()),
        Err(SyncError::Transport(e)) => (RoundOut::Unreachable(e.to_string()), Vec::new()),
        Err(e) => (RoundOut::Failed(e.to_string()), Vec::new()),
    }
}

#[derive(Default)]
struct Counters {
    rounds: AtomicU64,
    claims_sent: AtomicU64,
    changed_sent: AtomicU64,
    changed_received: AtomicU64,
    pull_now_received: AtomicU64,
}

fn manifest_fp(m: &Manifest) -> Fingerprint {
    m.entries.iter().map(|(p, e)| (p.clone(), e.hash.clone())).collect()
}

fn scan_fp(root: &Path, dir: &Path) -> Option<Fingerprint> {
    local_manifest(root, &SyncState { dir: dir.to_path_buf() }, &Limits::default()).ok().map(|r| manifest_fp(&r.manifest))
}

/// Text from a peer, as shown to the operator: no control characters, at most `MAX_PEER_TEXT` characters.
fn clean_text(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(MAX_PEER_TEXT).collect()
}

/// Lets an audit line through at most once per key per `every`, and remembers at most `cap` keys:
/// a prober that rotates identities can neither fill the log nor grow the map.
struct Limiter {
    seen: HashMap<String, Instant>,
    every: Duration,
    cap: usize,
}

impl Limiter {
    fn new(every: Duration, cap: usize) -> Limiter {
        Limiter { seen: HashMap::new(), every, cap }
    }

    fn allow(&mut self, key: &str, now: Instant) -> bool {
        if self.seen.len() >= self.cap {
            let every = self.every;
            self.seen.retain(|_, t| now.duration_since(*t) < every);
        }
        if self.seen.get(key).is_some_and(|t| now.duration_since(*t) < self.every) {
            return false;
        }
        // A full map of recent keys means a flood: say nothing more rather than grow.
        if self.seen.len() >= self.cap {
            return false;
        }
        self.seen.insert(key.to_string(), now);
        true
    }
}

/// What the serving side tells the actor. Floods collapse into one wake-up, so a member that
/// sends requests in a loop cannot grow the actor's queue.
#[derive(Default)]
struct Inbox {
    woken: AtomicBool,
    changed: Mutex<HashSet<String>>,
    pulls: Mutex<HashSet<String>>,
}

impl Inbox {
    fn wake(&self, tx: &UnboundedSender<Cmd>) {
        if !self.woken.swap(true, Ordering::SeqCst) {
            let _ = tx.send(Cmd::Wake);
        }
    }

    fn peer_changed(&self, spki: &str, tx: &UnboundedSender<Cmd>) {
        self.changed.lock().unwrap_or_else(|e| e.into_inner()).insert(spki.to_string());
        self.wake(tx);
    }

    fn peer_pull_now(&self, spki: &str, tx: &UnboundedSender<Cmd>) {
        self.pulls.lock().unwrap_or_else(|e| e.into_inner()).insert(spki.to_string());
        self.wake(tx);
    }

    fn touched(&self, tx: &UnboundedSender<Cmd>) {
        self.wake(tx);
    }

    /// Re-arms the wake-up first, so a change that arrives while the actor works is not lost.
    fn take(&self) -> (HashSet<String>, HashSet<String>) {
        self.woken.store(false, Ordering::SeqCst);
        let changed = std::mem::take(&mut *self.changed.lock().unwrap_or_else(|e| e.into_inner()));
        (changed, std::mem::take(&mut *self.pulls.lock().unwrap_or_else(|e| e.into_inner())))
    }
}

fn short(spki: &str) -> &str {
    &spki[..spki.len().min(8)]
}

fn audit_line(env: &Env, event: &str, outcome: &str, mut fields: Value) {
    let now = Utc::now();
    fields["v"] = json!(1);
    fields["ts"] = json!(now.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string());
    fields["via"] = json!("notes-sync");
    fields["tool"] = json!(format!("notes_sync.{event}"));
    fields["outcome"] = json!(outcome);
    fields["session"] = json!("");
    audit::append_at(&env.audit_dir, now, &fields.to_string(), audit::CAP_BYTES, &|_, len| len);
}

type Backoff = Arc<Mutex<HashMap<String, Instant>>>;

/// What a running host needs to do its work off the actor's thread.
#[derive(Clone)]
struct Ctx {
    env: Arc<Env>,
    net: Arc<SyncNet>,
    local: Arc<Local>,
    book: Arc<Mutex<PeerBook>>,
    group: Arc<Mutex<GroupState>>,
    me: String,
    counters: Arc<Counters>,
    /// When each unreachable member may be tried again; shared with the actor, which writes it.
    backoff: Backoff,
    /// LAN mode: peer-taught addresses outside the private ranges are not dialled.
    lan_only: bool,
}

impl Ctx {
    fn state(&self) -> SyncState {
        SyncState { dir: self.env.sync_dir.clone() }
    }

    async fn member(&self, spki: &str) -> Option<SyncMember> {
        self.env.directory.members().await.into_iter().find(|m| m.spki_hash == spki)
    }

    fn save_group(&self, g: &GroupState) {
        // Losing this write only means the next claim settles the state again.
        let _ = g.save(&self.env.sync_dir);
    }

    async fn dial(&self, m: &SyncMember) -> Result<crate::sync_net::PeerConn, String> {
        let addrs = self.book.lock().unwrap_or_else(|e| e.into_inner()).dial_addrs(&m.spki_hash, self.lan_only);
        self.net.connect(m.pub_key, &addrs).await
    }

    /// Connects (or reuses) and runs the `hello` exchange, including the vault-id check (P2-5).
    async fn reach(&self, m: &SyncMember) -> Result<crate::sync_net::PeerConn, RoundOut> {
        let mut conn = self.dial(m).await.map_err(RoundOut::Unreachable)?;
        let (epoch, active) = {
            let g = self.group.lock().unwrap_or_else(|e| e.into_inner());
            (g.epoch, g.active.clone())
        };
        let mine = Request::Hello { proto: PROTO, vault_id: self.local.vault_id.clone(), epoch, active, addrs: self.local.addrs.clone() };
        match hello(&mut conn, mine).await {
            Ok(Response::Hello { proto: PROTO, vault_id, addrs, .. }) => {
                let spki = m.spki_hash.clone();
                let learned = with_book(&self.book, move |b| b.learn(&spki, &vault_id, &addrs)).await;
                learned.map(|()| conn).map_err(RoundOut::Refused)
            }
            // A peer that has bound its socket but is not serving yet will be ready soon: not a refusal.
            Ok(Response::Refused(why)) if why == STARTING => Err(RoundOut::Unreachable("the peer is still starting".into())),
            Ok(Response::Refused(why)) => Err(RoundOut::Refused(why)),
            Ok(_) => Err(RoundOut::Failed("unexpected answer to hello".into())),
            Err(e) => Err(RoundOut::Unreachable(e.to_string())),
        }
    }

    /// Runs one round and returns what it wrote into the vault.
    async fn round(&self, spki: &str, allow_mass: Option<usize>) -> (RoundOut, Vec<Written>) {
        let Some(m) = self.member(spki).await else { return (RoundOut::NotMember, Vec::new()) };
        let conn = match self.reach(&m).await {
            Ok(c) => c,
            Err(out) => return (out, Vec::new()),
        };
        self.sync(&m, conn, allow_mass).await
    }

    async fn sync(&self, m: &SyncMember, conn: crate::sync_net::PeerConn, allow_mass: Option<usize>) -> (RoundOut, Vec<Written>) {
        let spki = m.spki_hash.as_str();
        let limits = Limits::default();
        let mut transport = StreamTransport::new(conn, &limits);
        let resolver = self.me < hex(&m.pub_key);
        self.counters.rounds.fetch_add(1, Ordering::SeqCst);
        let res = sync_round(&self.local.root, &self.state(), spki, &m.label, resolver, &mut transport, &limits, allow_mass, Utc::now()).await;
        if let Ok(r) = &res {
            audit_line(&self.env, "round", "ok", json!({ "peer": short(spki), "taken": r.taken, "deleted": r.deleted, "merged": r.merged, "conflicts": r.conflicts.len(), "failed": r.failed.len() }));
            if !r.conflicts.is_empty() {
                audit_line(&self.env, "conflict", "ok", json!({ "peer": short(spki), "count": r.conflicts.len() }));
            }
        }
        classify(res)
    }

    /// Members whose last attempt failed and whose next one is not due yet.
    fn waiting(&self) -> HashSet<String> {
        let now = Instant::now();
        self.backoff.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|(_, t)| **t > now).map(|(k, _)| k.clone()).collect()
    }

    /// Runs `job` for every member at once, each within `PEER_TIMEOUT`, so one dead member delays no other.
    async fn fan_out<T, F>(&self, members: Vec<SyncMember>, job: F) -> Vec<T>
    where
        T: Send + 'static,
        F: Fn(Ctx, SyncMember) -> BoxFuture<'static, Option<T>>,
    {
        let mut set = tokio::task::JoinSet::new();
        for m in members {
            let attempt = job(self.clone(), m);
            set.spawn(async move { tokio::time::timeout(PEER_TIMEOUT, attempt).await.ok().flatten() });
        }
        let mut out = Vec::new();
        while let Some(done) = set.join_next().await {
            if let Ok(Some(v)) = done {
                out.push(v);
            }
        }
        out
    }

    async fn notify(&self, pull_now: bool) {
        // A member that just failed to answer is tried again by the tick, not by every edit; Sync now asks anyway.
        let waiting = if pull_now { HashSet::new() } else { self.waiting() };
        let members: Vec<SyncMember> = self.env.directory.members().await.into_iter().filter(|m| !waiting.contains(&m.spki_hash)).collect();
        let sent = self
            .fan_out(members, move |ctx, m| {
                Box::pin(async move {
                    let mut conn = ctx.dial(&m).await.ok()?;
                    if pull_now { send_pull_now(&mut conn).await.ok() } else { send_changed(&mut conn).await.ok() }
                })
            })
            .await;
        self.counters.changed_sent.fetch_add(sent.len() as u64, Ordering::SeqCst);
    }

    async fn claim(&self, announce: bool) -> Done {
        let members = self.env.directory.members().await;
        let (mut rounds, mut wrote, mut reachable) = (Vec::new(), Vec::new(), Vec::new());
        // Rounds write the vault, so they stay one after another. A claim tries every member: its backoff may be stale.
        for m in &members {
            let (out, w) = self.round(&m.spki_hash, None).await;
            if matches!(out, RoundOut::Ok(_) | RoundOut::MassDelete(_)) {
                reachable.push(m.clone());
            }
            rounds.push((m.spki_hash.clone(), out));
            wrote.extend(w);
        }
        let epoch = begin_claim(&self.group.lock().unwrap_or_else(|e| e.into_inner()), &self.me);
        let me = self.me.clone();
        let replies = self
            .fan_out(reachable.clone(), move |ctx, m| {
                let me = me.clone();
                Box::pin(async move {
                    let mut conn = ctx.dial(&m).await.ok()?;
                    send_claim(&mut conn, epoch, &me).await.ok()
                })
            })
            .await;
        let member_keys: Vec<String> = members.iter().map(|m| hex(&m.pub_key)).collect();
        let confirmed = {
            let mut g = self.group.lock().unwrap_or_else(|e| e.into_inner());
            finish_claim(&mut g, &self.me, epoch, &replies, replies.len(), &member_keys);
            self.save_group(&g);
            g.confirmed
        };
        self.counters.claims_sent.fetch_add(1, Ordering::SeqCst);
        audit_line(&self.env, "claim", "ok", json!({ "epoch": epoch, "reachable": reachable.len(), "members": members.len(), "confirmed": confirmed }));
        if announce {
            self.notify(false).await;
        }
        Done { rounds, wrote, claimed: true }
    }

    async fn run(&self, job: Job) -> Done {
        match job {
            Job::Round { spki, allow_mass } => {
                let (out, wrote) = self.round(&spki, allow_mass).await;
                Done { rounds: vec![(spki, out)], wrote, claimed: false }
            }
            Job::Claim { announce } => self.claim(announce).await,
            Job::Notify { pull_now } => {
                self.notify(pull_now).await;
                Done { rounds: Vec::new(), wrote: Vec::new(), claimed: false }
            }
        }
    }
}

struct Inbound {
    slot: Arc<OnceLock<Arc<Local>>>,
    env: Arc<Env>,
    book: Arc<Mutex<PeerBook>>,
    group: Arc<Mutex<GroupState>>,
    me: String,
    counters: Arc<Counters>,
    inbox: Arc<Inbox>,
    backoff: Backoff,
    tx: UnboundedSender<Cmd>,
    /// Turned-away peers are logged once a minute each, and only so many at a time.
    limiter: Mutex<Limiter>,
}

impl Inbound {
    fn deny(&self, who: &str, event: &'static str) {
        let allowed = self.limiter.lock().unwrap_or_else(|e| e.into_inner()).allow(&format!("{who}:{event}"), Instant::now());
        if allowed {
            audit_line(&self.env, event, "denied", json!({ "peer": who }));
        }
    }
}

impl Handler for Inbound {
    fn denied(&self, peer: &str, event: &'static str) {
        self.deny(short(peer), event);
    }

    fn handle<'a>(&'a self, peer: String, req: Request, stream: &'a mut BiStream) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let Some(local) = self.slot.get() else {
                let _ = write_response(stream, &Response::Refused(STARTING.into())).await;
                return;
            };
            // `peer` is the connection's authenticated key; the spki is looked up from it, never read from the message.
            let members = self.env.directory.members().await;
            let Some(spki) = members.iter().find(|m| hex(&m.pub_key) == peer).map(|m| m.spki_hash.clone()) else {
                let _ = write_response(stream, &Response::Refused("not in group".into())).await;
                self.deny(short(&peer), "request_denied");
                return;
            };
            // A member that just reached us is alive, whatever our last attempt to reach it said.
            self.backoff.lock().unwrap_or_else(|e| e.into_inner()).remove(&spki);
            let refuse_vault = match &req {
                Request::Hello { vault_id, addrs, .. } => {
                    let (spki, vault_id, addrs) = (spki.clone(), vault_id.clone(), addrs.clone());
                    with_book(&self.book, move |b| b.learn(&spki, &vault_id, &addrs).is_err()).await
                }
                _ => self.book.lock().unwrap_or_else(|e| e.into_inner()).blocked(&spki),
            };
            if refuse_vault {
                let _ = write_response(stream, &Response::Refused("vault".into())).await;
                self.deny(short(&spki), "request_refused");
                self.inbox.touched(&self.tx);
                return;
            }
            if matches!(req, Request::Changed) {
                self.counters.changed_received.fetch_add(1, Ordering::SeqCst);
                self.inbox.peer_changed(&spki, &self.tx);
            }
            if matches!(req, Request::PullNow) {
                self.counters.pull_now_received.fetch_add(1, Ordering::SeqCst);
                self.inbox.peer_pull_now(&spki, &self.tx);
            }
            let served = serve_request(local, &self.group, &self.me, &peer, req, stream).await;
            if let Ok(Served::Claim) = served {
                let g = self.group.lock().unwrap_or_else(|e| e.into_inner()).clone();
                audit_line(&self.env, "claim_received", "ok", json!({ "peer": short(&spki), "epoch": g.epoch }));
            }
            if matches!(served, Ok(Served::Refused)) {
                self.deny(short(&spki), "request_refused");
            }
            if matches!(served, Ok(Served::Claim | Served::Hello)) {
                self.inbox.touched(&self.tx);
            }
        })
    }
}

/// Runs a peer-book operation off the async threads: it may write `peers.json`.
async fn with_book<R: Send + 'static>(book: &Arc<Mutex<PeerBook>>, f: impl FnOnce(&mut PeerBook) -> R + Send + 'static) -> R {
    let book = book.clone();
    tokio::task::spawn_blocking(move || f(&mut book.lock().unwrap_or_else(|e| e.into_inner()))).await.expect("peer book task")
}

struct Running {
    ctx: Ctx,
    watcher: Option<VaultWatch>,
}

/// See `Actor::build`.
struct Built {
    /// The config with the vault binding the host will use.
    cfg: SyncConfig,
    ctx: Ctx,
    watcher: Option<VaultWatch>,
    known: Option<Fingerprint>,
    me: String,
    slot: Arc<OnceLock<Arc<Local>>>,
    /// The vault folder is not the one the stored config names.
    rebound: bool,
}

#[derive(Default)]
struct PeerRt {
    refused: Option<String>,
    last_error: Option<String>,
    needs_confirm: Option<usize>,
    last_report: Option<ReportSummary>,
    last_round_ms: i64,
    was_connected: bool,
    fails: u32,
}

struct Actor {
    env: Arc<Env>,
    tx: UnboundedSender<Cmd>,
    shared: Arc<Mutex<Shared>>,
    cfg: SyncConfig,
    /// Why sync stopped by itself; shown until the operator switches it on again.
    halt: Option<String>,
    run: Option<Running>,
    group: Arc<Mutex<GroupState>>,
    book: Arc<Mutex<PeerBook>>,
    peers: HashMap<String, PeerRt>,
    queue: VecDeque<Job>,
    current: Option<Job>,
    /// Peers that sent `changed` while their round was running: one more round afterwards (P2-7).
    again: HashSet<String>,
    /// The vault as of the last round or the last change we acted on; a watcher event that leaves it equal is an echo.
    known: Option<Fingerprint>,
    local_pending: bool,
    last_sync_ms: Option<i64>,
    counters: Arc<Counters>,
    backoff: Backoff,
    inbox: Arc<Inbox>,
    me: String,
}

impl Actor {
    fn new(env: Arc<Env>, tx: UnboundedSender<Cmd>, shared: Arc<Mutex<Shared>>, cfg: SyncConfig) -> Actor {
        let group = Arc::new(Mutex::new(GroupState::load(&env.sync_dir)));
        let book = Arc::new(Mutex::new(PeerBook::load(&env.sync_dir)));
        Actor {
            env,
            tx,
            shared,
            cfg,
            halt: None,
            run: None,
            group,
            book,
            peers: HashMap::new(),
            queue: VecDeque::new(),
            current: None,
            again: HashSet::new(),
            known: None,
            local_pending: false,
            last_sync_ms: None,
            counters: Arc::default(),
            backoff: Arc::default(),
            inbox: Arc::default(),
            me: String::new(),
        }
    }

    async fn run(mut self, mut rx: UnboundedReceiver<Cmd>) {
        if self.cfg.enabled
            && let Err(e) = self.start_running().await
        {
            self.halt = Some(e);
        }
        self.publish().await;
        let mut tick = tokio::time::interval(self.env.timing.tick);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                cmd = rx.recv() => match cmd {
                    Some(cmd) => self.handle(cmd).await,
                    None => break,
                },
                _ = tick.tick() => self.handle(Cmd::Tick).await,
            }
            self.pump();
            self.publish().await;
        }
    }

    async fn handle(&mut self, cmd: Cmd) {
        match cmd {
            // Each reply goes out after the status is published: a status read that follows an acknowledged write must show it.
            Cmd::SetConfig(cfg, reply) => {
                let r = self.set_config(cfg).await;
                self.publish().await;
                let _ = reply.send(r);
            }
            Cmd::SetDevice { spki, on, addrs, reply } => {
                let r = self.set_device(&spki, on, addrs).await;
                self.publish().await;
                let _ = reply.send(r);
            }
            Cmd::SyncNow(reply) => {
                let r = self.sync_now().await;
                self.publish().await;
                let _ = reply.send(r);
            }
            Cmd::ConfirmDeletes(spki, count, reply) => {
                let ok = self.peers.get(&spki).is_some_and(|p| p.needs_confirm.is_some());
                if ok {
                    self.enqueue(Job::Round { spki, allow_mass: Some(count) });
                }
                self.publish().await;
                let _ = reply.send(if ok { Ok(()) } else { Err("nothing to confirm for this device".into()) });
            }
            Cmd::AppActive => {
                let active = is_active(&self.group.lock().unwrap_or_else(|e| e.into_inner()), &self.me);
                if self.run.is_some() && !active {
                    self.enqueue(Job::Claim { announce: false });
                }
            }
            Cmd::LocalChange => {
                if let Some(run) = &self.run {
                    run.ctx.local.forget_scan();
                }
                if self.current.is_some() {
                    self.local_pending = true;
                } else {
                    self.on_local_change().await;
                }
            }
            Cmd::Wake => {
                let (changed, pulls) = self.inbox.take();
                for spki in changed {
                    self.peer_changed(spki);
                }
                for spki in pulls {
                    self.pull_now(&spki);
                }
            }
            Cmd::Done(done) => self.on_done(done).await,
            Cmd::Tick => self.on_tick().await,
        }
    }

    // --- scheduling -------------------------------------------------------------------------

    /// Realtime devices pull on `changed`; the other modes sync when their own schedule says so.
    fn peer_changed(&mut self, spki: String) {
        if self.run.is_some() && self.cfg.mode == Mode::Realtime {
            self.pull(spki);
        }
    }

    /// The peer's Sync now: any mode pulls; a refused peer or a held mass delete stays as the tick leaves it.
    fn pull_now(&mut self, spki: &str) {
        if self.run.is_some() && self.peers.get(spki).is_none_or(|p| p.refused.is_none() && p.needs_confirm.is_none()) {
            self.pull(spki.to_string());
        }
    }

    fn pull(&mut self, spki: String) {
        if self.current == Some(Job::Round { spki: spki.clone(), allow_mass: None }) {
            self.again.insert(spki);
        } else {
            self.enqueue(Job::Round { spki, allow_mass: None });
        }
    }

    fn enqueue(&mut self, job: Job) {
        match &job {
            Job::Round { spki, allow_mass } => {
                if let Some(Job::Round { allow_mass: queued, .. }) = self.queue.iter_mut().find(|j| matches!(j, Job::Round { spki: s, .. } if s == spki)) {
                    *queued = (*queued).max(*allow_mass);
                    return;
                }
            }
            Job::Claim { announce } => {
                if let Some(Job::Claim { announce: queued }) = self.queue.iter_mut().find(|j| matches!(j, Job::Claim { .. })) {
                    *queued |= *announce;
                    return;
                }
            }
            Job::Notify { pull_now } => {
                if let Some(Job::Notify { pull_now: queued }) = self.queue.iter_mut().find(|j| matches!(j, Job::Notify { .. })) {
                    *queued |= *pull_now;
                    return;
                }
            }
        }
        self.queue.push_back(job);
    }

    fn pump(&mut self) {
        if self.current.is_some() {
            return;
        }
        let Some(run) = &self.run else {
            self.queue.clear();
            return;
        };
        let Some(job) = self.queue.pop_front() else { return };
        let (ctx, tx) = (run.ctx.clone(), self.tx.clone());
        self.current = Some(job.clone());
        let crashed = job.crashed();
        let handle = tokio::spawn(async move { ctx.run(job).await });
        // A job that panics must still end, or `current` would stay set and nothing would run again.
        tokio::spawn(async move {
            let done = handle.await.unwrap_or(crashed);
            let _ = tx.send(Cmd::Done(done));
        });
    }

    async fn on_done(&mut self, done: Done) {
        self.current = None;
        let mut changed_local = false;
        for (spki, out) in done.rounds {
            let rt = self.peers.entry(spki.clone()).or_default();
            rt.last_round_ms = now_ms();
            let failed = matches!(out, RoundOut::Failed(_));
            match out {
                RoundOut::Ok(summary) => {
                    changed_local |= summary.taken + summary.deleted + summary.merged + summary.conflicts > 0;
                    (rt.refused, rt.last_error, rt.needs_confirm, rt.fails) = (None, None, None, 0);
                    self.backoff.lock().unwrap_or_else(|e| e.into_inner()).remove(&spki);
                    rt.last_report = Some(summary);
                    self.last_sync_ms = Some(now_ms());
                }
                RoundOut::MassDelete(count) => {
                    rt.needs_confirm = Some(count);
                    audit_line(&self.env, "mass_delete_held", "ok", json!({ "peer": short(&spki), "count": count }));
                }
                RoundOut::Refused(why) => {
                    rt.refused = Some(clean_text(&why));
                    audit_line(&self.env, "round", "denied", json!({ "peer": short(&spki), "reason": "refused" }));
                }
                RoundOut::Unreachable(why) | RoundOut::Failed(why) => {
                    // Peer-supplied text can be in `why`; it is shown capped and clean, and never written to the audit.
                    let reason = if failed { "failed" } else { "unreachable" };
                    rt.last_error = Some(clean_text(&why));
                    rt.fails = rt.fails.saturating_add(1);
                    let wait = self.env.timing.tick.saturating_mul(1 << rt.fails.min(10)).min(MAX_BACKOFF);
                    self.backoff.lock().unwrap_or_else(|e| e.into_inner()).insert(spki.clone(), Instant::now() + wait);
                    audit_line(&self.env, "round", "failed", json!({ "peer": short(&spki), "reason": reason }));
                }
                RoundOut::NotMember => {}
            }
            if self.again.remove(&spki) {
                self.enqueue(Job::Round { spki: spki.clone(), allow_mass: None });
            }
        }
        if let Some(known) = &mut self.known {
            fold_known(known, &done.wrote);
        }
        // What the round wrote must show in the next manifest we serve, not a scan from before it.
        if let (false, Some(run)) = (done.wrote.is_empty(), &self.run) {
            run.ctx.local.forget_scan();
        }
        // Realtime: what this round changed here must reach every member, the one it came from included: that
        // member's next round adopts the new base, or its own next edit would look like a concurrent one.
        // It ends there, since a round that only adopts a base changes nothing and sends no notice.
        if changed_local && self.cfg.mode == Mode::Realtime && !done.claimed {
            self.enqueue(Job::Notify { pull_now: false });
        }
        if self.local_pending && self.queue.is_empty() {
            self.local_pending = false;
            self.on_local_change().await;
        }
    }

    /// A watcher event is a local edit only if the vault differs from what the last round left behind.
    async fn on_local_change(&mut self) {
        let Some(run) = &self.run else { return };
        let (root, dir) = (run.ctx.local.root.clone(), self.env.sync_dir.clone());
        let fp = tokio::task::spawn_blocking(move || scan_fp(&root, &dir)).await.ok().flatten();
        let Some(fp) = fp else { return };
        if self.known.as_ref() == Some(&fp) {
            return;
        }
        self.known = Some(fp);
        let active = is_active(&self.group.lock().unwrap_or_else(|e| e.into_inner()), &self.me);
        self.enqueue(if active { Job::Notify { pull_now: false } } else { Job::Claim { announce: true } });
    }

    async fn on_tick(&mut self) {
        if !self.cfg.enabled {
            return;
        }
        self.check_vault().await;
        let Some(run) = &self.run else { return };
        let (now, net) = (now_ms(), run.ctx.net.clone());
        let members = self.env.directory.members().await;
        net.retain(&members.iter().map(|m| m.pub_key).collect::<Vec<_>>());
        let mode = self.cfg.mode;
        if mode == Mode::Manual {
            return;
        }
        let rescan = i64::try_from(self.env.timing.rescan.as_millis()).unwrap_or(i64::MAX);
        for m in members {
            let rt = self.peers.entry(m.spki_hash.clone()).or_default();
            if rt.refused.is_some() || rt.needs_confirm.is_some() {
                continue;
            }
            let connected = net.peer(&m.pub_key).is_some();
            let reconnected = connected && !rt.was_connected;
            rt.was_connected = connected;
            let retry = self.backoff.lock().unwrap_or_else(|e| e.into_inner()).get(&m.spki_hash).is_none_or(|t| Instant::now() >= *t);
            let due = match mode {
                Mode::Interval(_) => next_interval_due(mode, rt.last_round_ms, now),
                _ => reconnected || (!connected && retry) || now - rt.last_round_ms >= rescan,
            };
            if due {
                self.enqueue(Job::Round { spki: m.spki_hash, allow_mass: None });
            }
        }
    }

    // --- vault binding and lifecycle --------------------------------------------------------

    /// Review Focus 2: a vault folder that changed or vanished stops sync; an old base never meets a new folder.
    async fn check_vault(&mut self) {
        if self.halt.is_some() {
            return;
        }
        let current = (self.env.vault_path)();
        let mut probe = self.cfg.clone();
        match probe.bind_vault(current.as_deref()) {
            VaultBinding::Same => {
                if self.run.is_none()
                    && let Err(e) = self.start_running().await
                {
                    self.halt = Some(e);
                }
            }
            VaultBinding::Missing => self.stop_running().await,
            // Enabled before any vault existed: the first folder to appear is the one to bind.
            VaultBinding::Changed if self.cfg.vault_path.is_none() => {
                if let Err(e) = self.start_running().await {
                    self.halt = Some(e);
                }
            }
            VaultBinding::Changed => {
                self.stop_running().await;
                clear_bases(self.env.sync_dir.clone()).await;
                self.cfg = probe;
                self.cfg.enabled = false;
                let _ = self.cfg.save(&self.env.sync_dir);
                self.halt = Some("The notes vault folder changed, so sync was switched off. Switch it on again to sync the new folder.".into());
                audit_line(&self.env, "vault_changed", "ok", json!({}));
            }
        }
    }

    /// Starts sync from the stored config (startup, or a vault that came back).
    async fn start_running(&mut self) -> Result<(), String> {
        let cfg = self.cfg.clone();
        let Some(built) = self.build(&cfg).await? else { return Ok(()) };
        if let Err(e) = self.commit_binding(&built).await {
            built.ctx.net.close().await;
            return Err(e);
        }
        self.cfg = built.cfg.clone();
        self.install(built).await;
        Ok(())
    }

    /// Everything a running host needs, ready but not yet in use: nothing outside it has changed, so a failure
    /// here leaves the current state as it was. `None` when no vault resolves right now.
    async fn build(&self, cfg: &SyncConfig) -> Result<Option<Built>, String> {
        let seed = self.env.directory.seed().await?;
        let me = hex(SecretKey::from_bytes(&seed).public().as_bytes());
        let Some(network) = cfg.network else { return Err("choose a network mode first".into()) };
        let current = (self.env.vault_path)();
        let mut cfg = cfg.clone();
        let rebound = match cfg.bind_vault(current.as_deref()) {
            VaultBinding::Missing => return Ok(None),
            VaultBinding::Changed => true,
            VaultBinding::Same => false,
        };
        let root = PathBuf::from(current.expect("a bound vault has a path"));
        let slot: Arc<OnceLock<Arc<Local>>> = Arc::default();
        let inbound = Inbound {
            slot: slot.clone(),
            env: self.env.clone(),
            book: self.book.clone(),
            group: self.group.clone(),
            me: me.clone(),
            counters: self.counters.clone(),
            inbox: self.inbox.clone(),
            backoff: self.backoff.clone(),
            tx: self.tx.clone(),
            limiter: Mutex::new(Limiter::new(AUDIT_EVERY, AUDIT_KEYS)),
        };
        let dir = self.env.directory.clone();
        let members: Members = Arc::new(move || {
            let dir = dir.clone();
            Box::pin(async move { dir.members().await.into_iter().map(|m| m.pub_key).collect() })
        });
        let mut opts = NetOptions::new(network);
        opts.bind = self.env.bind;
        opts.mdns = lan_service(&self.env.mdns, &cfg);
        let wanted_lan = opts.mdns.is_some();
        let net = Arc::new(SyncNet::bind(&seed, opts, members, Arc::new(inbound)).await?);
        if wanted_lan && !net.lan_discovery() {
            audit_line(&self.env, "lan_discovery", "failed", json!({ "reason": "mdns_unavailable" }));
        }
        let rest = async {
            let local = Arc::new(Local::new(root.clone(), SyncState { dir: self.env.sync_dir.clone() }, Limits::default(), cfg.vault_id.clone(), net.local_addrs(), self.env.timing.scan_ttl));
            let watcher = if cfg.mode == Mode::Realtime { Some(self.watch(&root)?) } else { None };
            let known = {
                let (root, dir) = (root.clone(), self.env.sync_dir.clone());
                tokio::task::spawn_blocking(move || scan_fp(&root, &dir)).await.ok().flatten()
            };
            Ok::<_, String>((local, watcher, known))
        };
        let (local, watcher, known) = match rest.await {
            Ok(parts) => parts,
            Err(e) => {
                net.close().await;
                return Err(e);
            }
        };
        let ctx = Ctx { env: self.env.clone(), net, local, book: self.book.clone(), group: self.group.clone(), me: me.clone(), counters: self.counters.clone(), backoff: self.backoff.clone(), lan_only: network == Network::Local };
        Ok(Some(Built { cfg, ctx, watcher, known, me, slot, rebound }))
    }

    /// A folder that was not the bound one starts without history; the new binding is saved before it is used.
    async fn commit_binding(&self, built: &Built) -> Result<(), String> {
        if built.rebound {
            clear_bases(self.env.sync_dir.clone()).await;
            built.cfg.save(&self.env.sync_dir).map_err(|e| format!("save config: {e}"))?;
        }
        Ok(())
    }

    /// Puts a built host into service. The endpoint starts accepting only now, after the handler can answer.
    async fn install(&mut self, built: Built) {
        self.stop_running().await;
        let Built { ctx, watcher, known, me, slot, .. } = built;
        let _ = slot.set(ctx.local.clone());
        ctx.net.serve();
        self.known = known;
        self.me = me;
        self.run = Some(Running { ctx, watcher });
        self.halt = None;
    }

    fn watch(&self, root: &Path) -> Result<VaultWatch, String> {
        let tx = self.tx.clone();
        watch(root, self.env.timing.debounce, move || {
            let _ = tx.send(Cmd::LocalChange);
        })
    }

    async fn stop_running(&mut self) {
        self.queue.clear();
        self.again.clear();
        self.local_pending = false;
        if let Some(run) = self.run.take() {
            drop(run.watcher);
            run.ctx.net.close().await;
        }
        for rt in self.peers.values_mut() {
            rt.was_connected = false;
        }
    }

    /// The new running state is built first; the config (memory and disk) changes only once that worked.
    async fn set_config(&mut self, mut new: SyncConfig) -> Result<(), String> {
        new.vault_id = self.cfg.vault_id.clone();
        new.vault_path = self.cfg.vault_path.clone();
        new.validate()?;
        let (was_enabled, was_mode) = (self.cfg.enabled, self.cfg.mode);
        let fresh = new.enabled && (self.run.is_none() || self.cfg.network != new.network || self.cfg.lan_discovery != new.lan_discovery);
        let built = if fresh { self.build(&new).await? } else { None };
        let staying = new.enabled && !fresh && self.run.is_some();
        let watcher = match (&self.run, staying && was_mode != new.mode) {
            (Some(run), true) if new.mode == Mode::Realtime => Some(Some(self.watch(&run.ctx.local.root)?)),
            (_, true) => Some(None),
            _ => None,
        };
        let to_save = built.as_ref().map_or(&new, |b| &b.cfg);
        let committed = match &built {
            Some(b) => self.commit_binding(b).await,
            None => Ok(()),
        };
        if let Err(e) = committed.and_then(|()| to_save.save(&self.env.sync_dir).map_err(|e| format!("save config: {e}"))) {
            if let Some(b) = built {
                b.ctx.net.close().await;
            }
            return Err(e);
        }
        let committed_cfg = to_save.clone();
        if self.run.is_some() && (!new.enabled || (fresh && built.is_none())) {
            self.stop_running().await;
        }
        self.cfg = committed_cfg;
        match (built, watcher) {
            (Some(b), _) => self.install(b).await,
            (None, Some(w)) => {
                if let Some(run) = &mut self.run {
                    run.watcher = w;
                }
            }
            (None, None) => {}
        }
        if self.cfg.enabled {
            self.halt = None;
        }
        if was_enabled != self.cfg.enabled {
            audit_line(&self.env, if self.cfg.enabled { "enabled" } else { "disabled" }, "ok", json!({}));
        }
        Ok(())
    }

    async fn set_device(&mut self, spki: &str, on: bool, addrs: Option<Vec<String>>) -> Result<(), String> {
        let addrs = addrs.as_deref().map(check_addrs).transpose()?;
        let peers = self.env.directory.peers().await;
        let was = peers.iter().find(|p| p.spki_hash == spki).ok_or("unknown device")?.in_group;
        let key = self.env.directory.members().await.into_iter().find(|m| m.spki_hash == spki).map(|m| m.pub_key);
        self.env.directory.set_vault_sync(spki, on).await?;
        let who = spki.to_string();
        with_book(&self.book, move |book| {
            if was != on {
                book.reset(&who);
            }
            if let Some(a) = addrs {
                book.set_addrs(&who, a);
            }
        })
        .await;
        if was != on {
            self.peers.remove(spki);
            self.backoff.lock().unwrap_or_else(|e| e.into_inner()).remove(spki);
            audit_line(&self.env, "group_change", "ok", json!({ "peer": short(spki), "in_group": on }));
        }
        if !on {
            if let (Some(run), Some(key)) = (&self.run, key) {
                run.ctx.net.drop_peer(&key);
            }
        } else if self.run.is_some() && self.cfg.mode == Mode::Realtime {
            self.enqueue(Job::Round { spki: spki.to_string(), allow_mass: None });
        }
        Ok(())
    }

    async fn sync_now(&mut self) -> Result<(), String> {
        if self.run.is_none() {
            return Err("sync is off".into());
        }
        for m in self.env.directory.members().await {
            let rt = self.peers.entry(m.spki_hash.clone()).or_default();
            if rt.needs_confirm.is_none() {
                self.enqueue(Job::Round { spki: m.spki_hash, allow_mass: None });
            }
        }
        self.enqueue(Job::Notify { pull_now: true });
        Ok(())
    }

    // --- status -----------------------------------------------------------------------------

    async fn publish(&mut self) {
        let status = self.snapshot().await;
        let changed = {
            let mut s = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let changed = s.status != status || s.config != self.cfg;
            s.status = status;
            s.config = self.cfg.clone();
            changed
        };
        if changed {
            (self.env.emit)();
        }
    }

    async fn snapshot(&self) -> SyncStatus {
        let state = match (&self.run, &self.halt) {
            (_, Some(why)) if !self.cfg.enabled || self.run.is_none() => HostState::Error(why.clone()),
            (None, _) if self.cfg.enabled => HostState::NoVault,
            (None, _) => HostState::Off,
            (Some(_), _) if self.current.is_some() => HostState::Syncing,
            (Some(_), _) => HostState::Idle,
        };
        let g = self.group.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let peers = self.env.directory.peers().await;
        let members = self.env.directory.members().await;
        let label_of = |hex_key: &str| -> Option<String> {
            if hex_key.is_empty() {
                None
            } else if hex_key == self.me {
                Some(self.cfg.device_label.clone())
            } else {
                members.iter().find(|m| hex(&m.pub_key) == hex_key).and_then(|m| peers.iter().find(|p| p.spki_hash == m.spki_hash)).map(|p| p.label.clone()).or_else(|| Some(hex_key[..hex_key.len().min(8)].to_string()))
            }
        };
        let book = self.book.lock().unwrap_or_else(|e| e.into_inner());
        let devices = peers
            .iter()
            .map(|p| {
                let rt = self.peers.get(&p.spki_hash);
                let live = self.run.as_ref().zip(members.iter().find(|m| m.spki_hash == p.spki_hash)).and_then(|(r, m)| r.ctx.net.peer(&m.pub_key));
                let connection = match (rt.and_then(|r| r.refused.clone()), live) {
                    (Some(why), _) => Conn::Refused(why),
                    (None, Some(c)) if c.is_direct() == Some(false) => Conn::Relayed,
                    (None, Some(_)) => Conn::Direct,
                    (None, None) => Conn::Offline,
                };
                DeviceStatus {
                    spki_hash: p.spki_hash.clone(),
                    label: p.label.clone(),
                    in_group: p.in_group,
                    connection,
                    needs_delete_confirm: rt.and_then(|r| r.needs_confirm),
                    last_report: rt.and_then(|r| r.last_report.clone()),
                    last_error: rt.and_then(|r| r.last_error.clone()),
                    addrs: book.get(&p.spki_hash).addrs,
                }
            })
            .collect();
        drop(book);
        let conflicts = self
            .known
            .iter()
            .flat_map(|fp| fp.keys())
            .filter(|p| p.as_str().contains(CONFLICT_MARK))
            .take(MAX_LISTED_CONFLICTS)
            .map(|p| p.to_string())
            .collect();
        SyncStatus {
            enabled: self.cfg.enabled,
            mode: self.cfg.mode,
            network: self.cfg.network,
            lan_discovery: self.cfg.lan_discovery,
            lan_discovery_running: self.run.as_ref().is_some_and(|r| r.ctx.net.lan_discovery()),
            device_label: self.cfg.device_label.clone(),
            state,
            active: label_of(&g.active),
            this_is_active: self.run.is_some() && is_active(&g, &self.me),
            claim_confirmed: g.confirmed,
            last_sync_ms: self.last_sync_ms,
            devices,
            conflicts,
            local_addrs: self.run.as_ref().map(|r| r.ctx.net.local_addrs()).unwrap_or_default(),
            vault_path: self.cfg.vault_path.clone(),
            stats: Stats {
                rounds: self.counters.rounds.load(Ordering::SeqCst),
                claims_sent: self.counters.claims_sent.load(Ordering::SeqCst),
                changed_sent: self.counters.changed_sent.load(Ordering::SeqCst),
                changed_received: self.counters.changed_received.load(Ordering::SeqCst),
                pull_now_received: self.counters.pull_now_received.load(Ordering::SeqCst),
            },
        }
    }
}


/// Removes every per-peer base (`base-<peer>.json`, `base-<peer>/`) and the manifest: a new folder starts without history.
async fn clear_bases(dir: PathBuf) {
    // A base directory can hold a whole vault's text: not a job for the async threads.
    let _ = tokio::task::spawn_blocking(move || {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("base-") {
                let path = e.path();
                let _ = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            }
        }
        let _ = std::fs::remove_file(dir.join("manifest.json"));
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tempfile::TempDir;

    /// (spki, label, public key, in group)
    type FakePeer = (String, String, [u8; 32], bool);

    struct FakeDir {
        seed: [u8; 32],
        peers: Mutex<Vec<FakePeer>>,
        seed_fails: AtomicBool,
        /// While set, `members` panics unless called from the actor's own task (which `seed` records).
        panic_in_jobs: AtomicBool,
        actor: Mutex<Option<tokio::task::Id>>,
    }

    impl FakeDir {
        fn empty() -> FakeDir {
            FakeDir { seed: [0; 32], peers: Mutex::new(Vec::new()), seed_fails: AtomicBool::new(false), panic_in_jobs: AtomicBool::new(false), actor: Mutex::new(None) }
        }
    }

    impl Directory for FakeDir {
        fn seed(&self) -> BoxFuture<'_, Result<Zeroizing<[u8; 32]>, String>> {
            Box::pin(async move {
                if self.seed_fails.load(Ordering::SeqCst) {
                    return Err("no identity".to_string());
                }
                *self.actor.lock().unwrap() = tokio::task::try_id();
                Ok(Zeroizing::new(self.seed))
            })
        }
        fn members(&self) -> BoxFuture<'_, Vec<SyncMember>> {
            Box::pin(async move {
                assert!(!self.panic_in_jobs.load(Ordering::SeqCst) || tokio::task::try_id() == *self.actor.lock().unwrap(), "a job crashed on purpose");
                let peers = self.peers.lock().unwrap();
                peers.iter().filter(|p| p.3).map(|p| SyncMember { spki_hash: p.0.clone(), label: p.1.clone(), pub_key: p.2 }).collect()
            })
        }
        fn peers(&self) -> BoxFuture<'_, Vec<DirPeer>> {
            Box::pin(async move { self.peers.lock().unwrap().iter().map(|p| DirPeer { spki_hash: p.0.clone(), label: p.1.clone(), in_group: p.3 }).collect() })
        }
        fn set_vault_sync(&self, spki_hash: &str, on: bool) -> BoxFuture<'_, Result<(), String>> {
            let spki = spki_hash.to_string();
            Box::pin(async move {
                let mut peers = self.peers.lock().unwrap();
                peers.iter_mut().find(|p| p.0 == spki).map(|p| p.3 = on).ok_or_else(|| "unknown peer".to_string())
            })
        }
    }

    struct Dev {
        host: SyncHost,
        dir: Arc<FakeDir>,
        vault: TempDir,
        state: TempDir,
        audit: TempDir,
        path: Arc<Mutex<Option<String>>>,
        events: Arc<AtomicUsize>,
        label: String,
        spki: String,
        key: [u8; 32],
    }

    fn dev(label: &str) -> Dev {
        dev_with(label, None)
    }

    /// `mdns`: the service name for LAN discovery; the other tests keep it off.
    fn dev_with(label: &str, mdns: Option<String>) -> Dev {
        let seed: [u8; 32] = rand::random();
        let key = *SecretKey::from_bytes(&seed).public().as_bytes();
        let (vault, state, audit) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir(vault.path().join(".obsidian")).unwrap();
        let path = Arc::new(Mutex::new(Some(vault.path().to_string_lossy().into_owned())));
        let events = Arc::new(AtomicUsize::new(0));
        let dir = Arc::new(FakeDir { seed, ..FakeDir::empty() });
        let (p, e) = (path.clone(), events.clone());
        let env = Env {
            sync_dir: state.path().to_path_buf(),
            audit_dir: audit.path().to_path_buf(),
            directory: dir.clone(),
            vault_path: Arc::new(move || p.lock().unwrap().clone()),
            emit: Arc::new(move || {
                e.fetch_add(1, Ordering::SeqCst);
            }),
            timing: Timing { debounce: Duration::from_millis(100), tick: Duration::from_millis(200), rescan: Duration::from_secs(1800), scan_ttl: Duration::ZERO },
            bind: Some("127.0.0.1:0".parse().unwrap()),
            mdns,
        };
        let host = SyncHost::start(env).unwrap();
        let spki: String = key.iter().map(|b| format!("{b:02x}")).collect();
        Dev { host, dir, vault, state, audit, path, events, label: label.to_string(), spki, key }
    }

    fn wait(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while !ok() {
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn put(d: &Dev, name: &str, text: &str) {
        std::fs::write(d.vault.path().join(name), text).unwrap();
    }

    /// What the watcher tells the host. The real one tells it as well, but macOS can take 20 s for that on a busy Mac.
    fn vault_changed(d: &Dev) {
        d.host.0.tx.send(Cmd::LocalChange).unwrap();
    }

    fn has(d: &Dev, name: &str, text: &str) -> bool {
        std::fs::read_to_string(d.vault.path().join(name)).is_ok_and(|t| t == text)
    }

    fn enable(d: &Dev, mode: Mode) {
        let mut c = d.host.config();
        (c.enabled, c.mode, c.network, c.device_label, c.lan_discovery) = (true, mode, Some(Network::Local), d.label.clone(), true);
        d.host.set_config(c).unwrap();
        wait("local address", 10, || !d.host.status().local_addrs.is_empty());
    }

    /// Both devices know each other as paired group members and where to dial.
    fn link(a: &Dev, b: &Dev) {
        for (x, y) in [(a, b), (b, a)] {
            x.dir.peers.lock().unwrap().push((y.spki.clone(), y.label.clone(), y.key, false));
        }
        for (x, y) in [(a, b), (b, a)] {
            x.host.set_device(&y.spki, true, Some(y.host.status().local_addrs)).unwrap();
        }
    }

    fn pair(mode: Mode) -> (Dev, Dev) {
        let (a, b) = (dev("alpha"), dev("beta"));
        enable(&a, mode);
        enable(&b, mode);
        link(&a, &b);
        (a, b)
    }

    fn device(d: &Dev, of: &Dev) -> DeviceStatus {
        d.host.status().devices.into_iter().find(|x| x.spki_hash == of.spki).unwrap()
    }

    use muya_core::vault_sync::wire::Response as Resp;

    struct NullHandler;

    impl Handler for NullHandler {
        fn handle<'a>(&'a self, _peer: String, _req: Request, _stream: &'a mut BiStream) -> BoxFuture<'a, ()> {
            Box::pin(async {})
        }
    }

    /// Answers `hello` with a fixed response, counts `changed` and never answers it.
    struct Scripted {
        hello: Resp,
        changed: Arc<AtomicUsize>,
    }

    impl Handler for Scripted {
        fn handle<'a>(&'a self, _peer: String, req: Request, stream: &'a mut BiStream) -> BoxFuture<'a, ()> {
            Box::pin(async move {
                match req {
                    Request::Changed => {
                        self.changed.fetch_add(1, Ordering::SeqCst);
                        let _ = write_response(stream, &Resp::Ok).await;
                    }
                    _ => {
                        let _ = write_response(stream, &self.hello).await;
                    }
                }
            })
        }
    }

    /// A bare endpoint that only `allow` may talk to.
    async fn raw_node(allow: Vec<[u8; 32]>, handler: Arc<dyn Handler>) -> (SyncNet, [u8; 32], Vec<String>) {
        raw_node_on(allow, handler, None).await
    }

    /// `mdns`: announce and look up on the LAN under this service name.
    async fn raw_node_on(allow: Vec<[u8; 32]>, handler: Arc<dyn Handler>, mdns: Option<String>) -> (SyncNet, [u8; 32], Vec<String>) {
        let seed: [u8; 32] = rand::random();
        let members: Members = Arc::new(move || {
            let now = allow.clone();
            Box::pin(async move { now })
        });
        let opts = NetOptions { network: Network::Local, bind: Some("127.0.0.1:0".parse().unwrap()), idle: Duration::from_secs(60), mdns };
        let net = SyncNet::bind(&seed, opts, members, handler).await.unwrap();
        net.serve();
        let addrs = net.local_addrs();
        (net, *SecretKey::from_bytes(&seed).public().as_bytes(), addrs)
    }

    /// The production LAN discovery setting.
    fn lan() -> Option<String> {
        Some(crate::sync_net::MDNS_SERVICE.to_string())
    }

    /// Answers every request with `Ok` and counts them.
    struct Answer(Arc<AtomicUsize>);

    impl Handler for Answer {
        fn handle<'a>(&'a self, _peer: String, _req: Request, stream: &'a mut BiStream) -> BoxFuture<'a, ()> {
            Box::pin(async move {
                self.0.fetch_add(1, Ordering::SeqCst);
                let _ = write_response(stream, &Resp::Ok).await;
            })
        }
    }

    /// Why an mDNS host test cannot say anything here (printed by the caller), or `None`.
    fn lan_skip(d: &Dev) -> Option<&'static str> {
        if !crate::sync_net::multicast_interface() {
            return Some("no multicast-capable interface");
        }
        audit_of(d).contains("\"tool\":\"notes_sync.lan_discovery\"").then_some("mDNS could not start here (the host reported discovery off)")
    }

    /// `a` knows `x` as a group member at `x`'s address.
    fn add_member(a: &Dev, label: &str, key: [u8; 32], addrs: Vec<String>) -> String {
        let spki = hex(&key);
        a.dir.peers.lock().unwrap().push((spki.clone(), label.to_string(), key, false));
        a.host.set_device(&spki, true, Some(addrs)).unwrap();
        spki
    }

    fn audit_of(d: &Dev) -> String {
        std::fs::read_dir(d.audit.path()).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect()
    }

    #[test]
    fn confirm_deletes_is_bound_to_the_count_that_was_shown() {
        let (a, b) = pair(Mode::Manual);
        for i in 0..20 {
            put(&a, &format!("n{i}.md"), &format!("note {i}"));
        }
        b.host.sync_now().unwrap();
        wait("b has all twenty", 15, || (0..20).all(|i| has(&b, &format!("n{i}.md"), &format!("note {i}"))));
        wait("idle", 10, || b.host.status().state == HostState::Idle);
        // B's Sync now made A pull too; A deletes only what that round has shown it B holds.
        wait("a has pulled from b", 15, || a.host.status().stats.rounds >= 1 && a.host.status().state == HostState::Idle);
        for i in 5..20 {
            std::fs::remove_file(a.vault.path().join(format!("n{i}.md"))).unwrap();
        }
        b.host.sync_now().unwrap();
        wait("b parks 15 deletes", 15, || device(&b, &a).needs_delete_confirm == Some(15));
        // The operator saw 15; the peer deletes four more before the confirmation arrives.
        for i in 1..5 {
            std::fs::remove_file(a.vault.path().join(format!("n{i}.md"))).unwrap();
        }
        b.host.confirm_deletes(&a.spki, 15).unwrap();
        wait("b holds again with the new count", 15, || device(&b, &a).needs_delete_confirm == Some(19));
        assert!((0..20).all(|i| has(&b, &format!("n{i}.md"), &format!("note {i}"))), "nothing was deleted");
        b.host.confirm_deletes(&a.spki, 19).unwrap();
        wait("the shown count goes through", 15, || (1..20).all(|i| !b.vault.path().join(format!("n{i}.md")).exists()));
    }

    #[test]
    fn the_status_names_the_bound_folder() {
        let d = dev("alpha");
        assert_eq!(d.host.status().vault_path, None, "nothing bound yet");
        enable(&d, Mode::Manual);
        let s = d.host.status();
        assert!(s.vault_path.is_some(), "{s:?}");
        assert_eq!(s.vault_path, d.host.config().vault_path);
    }

    #[test]
    fn a_failed_set_config_leaves_the_old_state_running() {
        let d = dev("alpha");
        enable(&d, Mode::Manual);
        let addrs = d.host.status().local_addrs;
        d.dir.seed_fails.store(true, Ordering::SeqCst);
        let mut c = d.host.config();
        c.network = Some(Network::Any);
        assert!(d.host.set_config(c).is_err());
        assert_eq!(d.host.config().network, Some(Network::Local), "memory keeps the old config");
        assert_eq!(SyncConfig::load(d.state.path()).network, Some(Network::Local), "and so does the disk");
        let s = d.host.status();
        assert_eq!((s.state.clone(), s.local_addrs.clone()), (HostState::Idle, addrs), "the old endpoint still runs: {s:?}");
    }

    #[test]
    fn a_panicking_job_does_not_wedge_the_queue() {
        // Not about discovery, but run as shipped when the machine can: the later dial then waits on the LAN lookup.
        let d = dev_with("alpha", crate::sync_net::multicast_interface().then(lan).flatten());
        enable(&d, Mode::Manual);
        let peer = add_member_plain(&d, "x");
        d.dir.panic_in_jobs.store(true, Ordering::SeqCst);
        d.host.sync_now().unwrap();
        wait("the failure shows", 30, || d.host.status().devices.iter().find(|x| x.spki_hash == peer).is_some_and(|x| x.last_error.is_some()));
        assert_eq!(d.host.status().state, HostState::Idle, "the job is not still 'running'");
        d.dir.panic_in_jobs.store(false, Ordering::SeqCst);
        d.host.sync_now().unwrap();
        // The next job dials a member with no address: it ends with the bounded lookup wait, not the crashed marker.
        wait("the next job runs", 30, || d.host.status().devices.iter().any(|x| x.last_error.as_deref().is_some_and(|e| e != "the sync job crashed")));
    }

    fn add_member_plain(d: &Dev, label: &str) -> String {
        let key = *SecretKey::from_bytes(&rand::random()).public().as_bytes();
        let spki = hex(&key);
        d.dir.peers.lock().unwrap().push((spki.clone(), label.to_string(), key, true));
        spki
    }

    #[test]
    fn clean_text_strips_controls_and_caps_the_length() {
        let nasty = format!("\u{1b}[31mred\u{0}\n{}", "x".repeat(5000));
        let cleaned = clean_text(&nasty);
        assert!(cleaned.chars().count() <= MAX_PEER_TEXT, "{}", cleaned.len());
        assert!(!cleaned.chars().any(char::is_control), "{cleaned:?}");
        assert!(cleaned.starts_with("[31mred"), "{cleaned:?}");
        assert_eq!(clean_text("vault"), "vault");
    }

    #[test]
    fn a_peers_refusal_text_is_capped_and_cleaned_in_the_status() {
        let a = dev("alpha");
        enable(&a, Mode::Manual);
        let hostile = Resp::Refused(format!("\u{1b}[2J{}", "A".repeat(5000)));
        let (net, key, addrs) = tokio_block(raw_node(vec![a.key], Arc::new(Scripted { hello: hostile, changed: Arc::default() })));
        let x = add_member(&a, "x", key, addrs);
        a.host.sync_now().unwrap();
        wait("a shows the refusal", 15, || matches!(a.host.status().devices.iter().find(|d| d.spki_hash == x).map(|d| d.connection.clone()), Some(Conn::Refused(_))));
        let Conn::Refused(why) = a.host.status().devices.iter().find(|d| d.spki_hash == x).unwrap().connection.clone() else { unreachable!() };
        assert!(why.chars().count() <= MAX_PEER_TEXT && !why.chars().any(char::is_control), "{why:?}");
        drop(net);
    }

    #[test]
    fn a_peer_that_says_starting_is_unreachable_not_refused() {
        let a = dev("alpha");
        enable(&a, Mode::Manual);
        let starting = Resp::Refused("starting".into());
        let (net, key, addrs) = tokio_block(raw_node(vec![a.key], Arc::new(Scripted { hello: starting, changed: Arc::default() })));
        let x = add_member(&a, "x", key, addrs);
        a.host.sync_now().unwrap();
        wait("a records the failed attempt", 15, || a.host.status().devices.iter().find(|d| d.spki_hash == x).is_some_and(|d| d.last_error.is_some() || matches!(d.connection, Conn::Refused(_))));
        let d = a.host.status().devices.into_iter().find(|d| d.spki_hash == x).unwrap();
        assert!(d.last_error.is_some() && !matches!(d.connection, Conn::Refused(_)), "a peer that is still starting is retried, not refused for good: {d:?}");
        drop(net);
    }

    /// Runs a future on a throwaway runtime and keeps its endpoint alive on that runtime's threads.
    fn tokio_block<T>(f: impl std::future::Future<Output = T>) -> T {
        use std::sync::OnceLock;
        static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
        RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap()).block_on(f)
    }

    #[test]
    fn learned_addresses_never_replace_the_operators() {
        let dir = tempfile::tempdir().unwrap();
        let mut book = PeerBook::load(dir.path());
        book.set_addrs("p1", vec!["10.0.0.9:7000".into()]);
        book.learn("p1", "v", &["10.0.0.1:4001".into(), "10.0.0.2:4002".into()]).unwrap();
        let info = book.get("p1");
        assert_eq!(info.addrs, vec!["10.0.0.9:7000".to_string()], "the operator's list is untouched");
        assert_eq!(info.learned, vec!["10.0.0.1:4001".to_string(), "10.0.0.2:4002".to_string()]);
        assert_eq!(book.dial_addrs("p1", true), vec!["10.0.0.9:7000", "10.0.0.1:4001", "10.0.0.2:4002"]);
        let many: Vec<String> = (1..=20).map(|p| format!("10.0.0.1:{}", 5000 + p)).collect();
        book.learn("p1", "v", &many).unwrap();
        assert!(book.dial_addrs("p1", true).len() <= MAX_ADDRS);
        assert_eq!(book.dial_addrs("p1", true)[0], "10.0.0.9:7000", "the operator's address stays first");
        assert!(PeerBook::load(dir.path()).get("p1").learned.len() <= MAX_ADDRS, "learned addresses keep the limits on disk too");
    }

    #[test]
    fn the_peer_book_writes_only_when_something_changed() {
        let dir = tempfile::tempdir().unwrap();
        let mut book = PeerBook::load(dir.path());
        book.learn("p1", "v", &["10.0.0.1:4001".into()]).unwrap();
        let file = dir.path().join("peers.json");
        assert!(file.exists());
        std::fs::remove_file(&file).unwrap();
        book.learn("p1", "v", &["10.0.0.1:4001".into()]).unwrap();
        assert!(!file.exists(), "the same hello again changes nothing, so nothing is written");
        book.learn("p1", "v", &["10.0.0.1:4002".into()]).unwrap();
        assert!(file.exists(), "a new address is saved");
    }

    #[test]
    fn a_flood_of_requests_leaves_one_wake_up_in_the_queue() {
        let (tx, mut rx) = unbounded_channel();
        let inbox = Inbox::default();
        for i in 0..1000 {
            inbox.peer_changed(&format!("p{}", i % 3), &tx);
            inbox.touched(&tx);
        }
        let mut queued = 0;
        while rx.try_recv().is_ok() {
            queued += 1;
        }
        assert!(queued <= 1, "{queued} commands queued");
        assert_eq!(inbox.take().0.len(), 3, "but the actor still learns who changed");
    }

    #[test]
    fn a_pull_request_is_kept_apart_from_a_change_notice() {
        let (tx, _rx) = unbounded_channel();
        let inbox = Inbox::default();
        inbox.peer_pull_now("p1", &tx);
        inbox.peer_changed("p2", &tx);
        let (changed, pulls) = inbox.take();
        assert_eq!((changed.into_iter().collect::<Vec<_>>(), pulls.into_iter().collect::<Vec<_>>()), (vec!["p2".to_string()], vec!["p1".to_string()]));
    }

    #[test]
    fn the_limiter_lets_one_line_per_key_per_interval_and_stays_bounded() {
        let mut l = Limiter::new(Duration::from_secs(60), 100);
        let t0 = Instant::now();
        assert!(l.allow("a", t0));
        assert!(!l.allow("a", t0 + Duration::from_secs(5)), "the same key again within the minute");
        assert!(l.allow("b", t0 + Duration::from_secs(5)));
        assert!(l.allow("a", t0 + Duration::from_secs(61)), "and again after it");
        for i in 0..10_000 {
            l.allow(&format!("k{i}"), t0 + Duration::from_secs(62));
        }
        assert!(l.seen.len() <= 100, "{} keys remembered", l.seen.len());
    }

    #[test]
    fn fold_known_takes_only_what_the_round_wrote() {
        let rp = |s: &str| RelPath::parse(s).unwrap();
        let mut known: Fingerprint = [(rp("kept.md"), "old".to_string()), (rp("gone.md"), "g".to_string())].into();
        // The user edited `edited.md` while the round ran; the round did not write it.
        fold_known(&mut known, &[(rp("taken.md"), Some("t".into())), (rp("gone.md"), None)]);
        assert_eq!(known, [(rp("kept.md"), "old".to_string()), (rp("taken.md"), "t".to_string())].into());
        assert!(!known.contains_key(&rp("edited.md")));
    }

    #[test]
    fn a_round_that_stopped_after_writing_still_reports_what_it_wrote() {
        let wrote = vec![(RelPath::parse("pic.png").unwrap(), Some("h".to_string()))];
        let (out, got) = classify(Err(SyncError::Interrupted { wrote: wrote.clone(), cause: Box::new(SyncError::Io(std::io::Error::other("disk"))) }));
        assert!(matches!(out, RoundOut::Failed(_)), "{out:?}");
        assert_eq!(got, wrote);
        let (out, got) = classify(Err(SyncError::MassDelete { count: 3, base: 4 }));
        assert!(matches!(out, RoundOut::MassDelete(3)) && got.is_empty());
    }

    #[test]
    fn a_failed_round_is_audited_without_the_reason_text() {
        let (a, b) = pair(Mode::Manual);
        put(&a, "one.md", "1");
        b.host.sync_now().unwrap();
        wait("b has one.md", 15, || has(&b, "one.md", "1"));
        a.host.set_device(&b.spki, false, None).unwrap();
        b.host.sync_now().unwrap();
        wait("b fails to reach a", 15, || device(&b, &a).last_error.is_some());
        wait("the failure is in the audit", 10, || audit_of(&b).contains("\"outcome\":\"failed\""));
        let text = audit_of(&b);
        assert!(text.contains(&format!("\"peer\":\"{}\"", short(&a.spki))), "{text}");
        assert!(!text.contains(&a.spki), "only the 8-character prefix: {text}");
    }

    #[test]
    fn a_rejected_handshake_is_audited_once_per_minute_per_peer() {
        let a = dev("alpha");
        enable(&a, Mode::Manual);
        let (stranger, skey, _) = tokio_block(raw_node(vec![a.key], Arc::new(NullHandler)));
        let addrs = a.host.status().local_addrs;
        for _ in 0..3 {
            let conn = tokio_block(stranger.connect(a.key, &addrs));
            if conn.is_ok() {
                std::thread::sleep(Duration::from_millis(400));
            }
            stranger.drop_peer(&a.key);
        }
        wait("the rejection is audited", 10, || audit_of(&a).contains("\"outcome\":\"denied\""));
        std::thread::sleep(Duration::from_millis(500));
        let text = audit_of(&a);
        assert_eq!(text.matches("handshake_denied").count(), 1, "three attempts, one line: {text}");
        assert!(text.contains(&format!("\"peer\":\"{}\"", short(&hex(&skey)))) && !text.contains(&hex(&skey)), "{text}");
    }

    /// Counts the two kinds of notice and answers both.
    struct Notices {
        changed: Arc<AtomicUsize>,
        pulled: Arc<AtomicUsize>,
    }

    impl Handler for Notices {
        fn handle<'a>(&'a self, _peer: String, req: Request, stream: &'a mut BiStream) -> BoxFuture<'a, ()> {
            Box::pin(async move {
                match req {
                    Request::Changed => self.changed.fetch_add(1, Ordering::SeqCst),
                    Request::PullNow => self.pulled.fetch_add(1, Ordering::SeqCst),
                    _ => 0,
                };
                let _ = write_response(stream, &Resp::Ok).await;
            })
        }
    }

    /// A `Ctx` over a bound endpoint with identity `seed`, whose group is `members` (spki, key, addresses).
    fn test_ctx(dirs: &[TempDir; 3], seed: [u8; 32], members: Vec<(String, [u8; 32], Vec<String>)>) -> Ctx {
        let [state, audit, vault] = dirs;
        std::fs::create_dir_all(vault.path().join(".obsidian")).unwrap();
        let a_key = *SecretKey::from_bytes(&seed).public().as_bytes();
        let mut book = PeerBook::load(state.path());
        let mut peers = Vec::new();
        for (spki, key, addrs) in members {
            book.set_addrs(&spki, addrs);
            peers.push((spki, "peer".to_string(), key, true));
        }
        let dir = Arc::new(FakeDir { seed, peers: Mutex::new(peers), ..FakeDir::empty() });
        let d2 = dir.clone();
        let list: Members = Arc::new(move || {
            let d = d2.clone();
            Box::pin(async move { d.members().await.into_iter().map(|m| m.pub_key).collect() })
        });
        let opts = NetOptions { network: Network::Local, bind: Some("127.0.0.1:0".parse().unwrap()), idle: Duration::from_secs(60), mdns: None };
        let net = Arc::new(tokio_block(SyncNet::bind(&seed, opts, list, Arc::new(NullHandler))).unwrap());
        tokio_block(async { net.serve() });
        let env = Arc::new(Env {
            sync_dir: state.path().to_path_buf(),
            audit_dir: audit.path().to_path_buf(),
            directory: dir,
            vault_path: Arc::new(|| None),
            emit: Arc::new(|| {}),
            timing: Timing::default(),
            bind: None,
            mdns: None,
        });
        let local = Arc::new(Local::new(vault.path().to_path_buf(), SyncState { dir: state.path().to_path_buf() }, Limits::default(), "v".into(), vec![], Duration::ZERO));
        Ctx { env, net, local, book: Arc::new(Mutex::new(book)), group: Arc::default(), me: hex(&a_key), counters: Arc::default(), backoff: Arc::default(), lan_only: true }
    }

    fn temp_dirs() -> [TempDir; 3] {
        [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()]
    }

    /// An actor that has not been started; `running` gives it a (never used) endpoint, as an enabled host has.
    fn test_actor(dirs: &[TempDir; 3], mode: Mode, running: bool) -> Actor {
        let ctx = test_ctx(dirs, rand::random(), Vec::new());
        let cfg = SyncConfig { enabled: running, mode, ..SyncConfig::default() };
        let (tx, _rx) = unbounded_channel();
        let shared = Arc::new(Mutex::new(Shared { status: blank_status(&cfg), config: cfg.clone() }));
        let mut actor = Actor::new(ctx.env.clone(), tx, shared, cfg);
        if running {
            actor.run = Some(Running { ctx, watcher: None });
        }
        actor
    }

    fn round(spki: &str) -> Job {
        Job::Round { spki: spki.into(), allow_mass: None }
    }

    #[test]
    fn a_pull_request_enqueues_one_round_in_every_mode() {
        for mode in [Mode::Realtime, Mode::Interval(5), Mode::Manual] {
            let dirs = temp_dirs();
            let mut a = test_actor(&dirs, mode, true);
            a.pull_now("p1");
            a.pull_now("p1");
            assert_eq!(a.queue, VecDeque::from([round("p1")]), "{mode:?}");
        }
    }

    #[test]
    fn a_pull_request_to_a_host_that_is_off_enqueues_nothing() {
        let dirs = temp_dirs();
        let mut a = test_actor(&dirs, Mode::Manual, false);
        a.pull_now("p1");
        assert!(a.queue.is_empty());
    }

    #[test]
    fn a_pull_request_skips_a_refused_peer_and_a_held_mass_delete() {
        let dirs = temp_dirs();
        let mut a = test_actor(&dirs, Mode::Manual, true);
        a.peers.entry("r".into()).or_default().refused = Some("vault".into());
        a.peers.entry("h".into()).or_default().needs_confirm = Some(9);
        a.pull_now("r");
        a.pull_now("h");
        assert!(a.queue.is_empty(), "{:?}", a.queue);
    }

    #[test]
    fn a_queued_notice_becomes_a_pull_request_when_sync_now_asks() {
        let dirs = temp_dirs();
        let mut a = test_actor(&dirs, Mode::Manual, true);
        a.enqueue(Job::Notify { pull_now: false });
        a.enqueue(Job::Notify { pull_now: true });
        a.enqueue(Job::Notify { pull_now: false });
        assert_eq!(a.queue, VecDeque::from([Job::Notify { pull_now: true }]));
    }

    #[test]
    fn sync_now_reaches_a_member_in_backoff_and_an_edit_does_not() {
        let dirs = temp_dirs();
        let (changed, pulled) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let seed: [u8; 32] = rand::random();
        let a_key = *SecretKey::from_bytes(&seed).public().as_bytes();
        let (b_net, b_key, b_addrs) = tokio_block(raw_node(vec![a_key], Arc::new(Notices { changed: changed.clone(), pulled: pulled.clone() })));
        let bee = hex(&b_key);
        let ctx = test_ctx(&dirs, seed, vec![(bee.clone(), b_key, b_addrs)]);
        ctx.backoff.lock().unwrap().insert(bee, Instant::now() + Duration::from_secs(600));
        let c = ctx.clone();
        tokio_block(async move { c.notify(false).await });
        assert_eq!((changed.load(Ordering::SeqCst), pulled.load(Ordering::SeqCst)), (0, 0), "an edit leaves a member in backoff alone");
        tokio_block(async move { ctx.notify(true).await });
        assert_eq!((changed.load(Ordering::SeqCst), pulled.load(Ordering::SeqCst)), (0, 1), "Sync now asks it with a pull request");
        drop(b_net);
    }

    #[test]
    fn one_unreachable_member_does_not_delay_notifying_another() {
        let state = tempfile::tempdir().unwrap();
        let audit = tempfile::tempdir().unwrap();
        let vault = tempfile::tempdir().unwrap();
        std::fs::create_dir(vault.path().join(".obsidian")).unwrap();
        let seed: [u8; 32] = rand::random();
        let a_key = *SecretKey::from_bytes(&seed).public().as_bytes();
        let changed = Arc::new(AtomicUsize::new(0));
        let (b_net, b_key, b_addrs) = tokio_block(raw_node(vec![a_key], Arc::new(Scripted { hello: Resp::Ok, changed: changed.clone() })));
        // The ghost's address swallows every packet: connecting to it takes the full connect timeout.
        let blackhole = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let ghost_key = *SecretKey::from_bytes(&rand::random()).public().as_bytes();
        let (ghost, bee) = (hex(&ghost_key), hex(&b_key));
        let dir = Arc::new(FakeDir { seed, peers: Mutex::new(vec![(ghost.clone(), "ghost".into(), ghost_key, true), (bee.clone(), "bee".into(), b_key, true)]), ..FakeDir::empty() });
        let mut book = PeerBook::load(state.path());
        book.set_addrs(&ghost, vec![blackhole.local_addr().unwrap().to_string()]);
        book.set_addrs(&bee, b_addrs);
        let d2 = dir.clone();
        let members: Members = Arc::new(move || {
            let d = d2.clone();
            Box::pin(async move { d.members().await.into_iter().map(|m| m.pub_key).collect() })
        });
        let opts = NetOptions { network: Network::Local, bind: Some("127.0.0.1:0".parse().unwrap()), idle: Duration::from_secs(60), mdns: None };
        let net = Arc::new(tokio_block(SyncNet::bind(&seed, opts, members, Arc::new(NullHandler))).unwrap());
        tokio_block(async { net.serve() });
        let env = Arc::new(Env {
            sync_dir: state.path().to_path_buf(),
            audit_dir: audit.path().to_path_buf(),
            directory: dir,
            vault_path: Arc::new(|| None),
            emit: Arc::new(|| {}),
            timing: Timing::default(),
            bind: None,
            mdns: None,
        });
        let local = Arc::new(Local::new(vault.path().to_path_buf(), SyncState { dir: state.path().to_path_buf() }, Limits::default(), "v".into(), vec![], Duration::ZERO));
        let ctx = Ctx { env, net, local, book: Arc::new(Mutex::new(book)), group: Arc::default(), me: hex(&a_key), counters: Arc::default(), backoff: Arc::default(), lan_only: true };
        let started = Instant::now();
        tokio_block(async { tokio::spawn(async move { ctx.notify(false).await }); });
        wait("the reachable member hears about it", 4, || changed.load(Ordering::SeqCst) == 1);
        assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
        drop((b_net, blackhole));
    }

    /// Production setting (LAN discovery on): a member with no address that never answers fails after the bounded
    /// wait, and a reachable member queued behind it is served right after, not after the crate's 10 s.
    #[test]
    fn with_lan_discovery_on_an_unreachable_member_does_not_hold_a_reachable_one() {
        let d = dev_with("alpha", lan());
        enable(&d, Mode::Manual);
        if let Some(why) = lan_skip(&d) {
            eprintln!("SKIPPED with_lan_discovery_on_an_unreachable_member_does_not_hold_a_reachable_one: {why}");
            return;
        }
        // The ghost is listed first, so its round runs first.
        let ghost = add_member_plain(&d, "ghost");
        let hits = Arc::new(AtomicUsize::new(0));
        let (bee_net, bee_key, bee_addrs) = tokio_block(raw_node(vec![d.key], Arc::new(Answer(hits.clone()))));
        add_member(&d, "bee", bee_key, bee_addrs);
        let started = Instant::now();
        d.host.sync_now().unwrap();
        wait("the reachable member is asked", 25, || hits.load(Ordering::SeqCst) >= 1);
        let bee_after = started.elapsed();
        wait("the ghost's failure shows", 25, || d.host.status().devices.iter().find(|x| x.spki_hash == ghost).is_some_and(|x| x.last_error.is_some()));
        eprintln!("MEASURED host: ghost failed after {:?}, the reachable member was asked after {bee_after:?}", started.elapsed());
        assert!(bee_after < Duration::from_secs(8), "the reachable member waited {bee_after:?} behind the ghost");
        let err = d.host.status().devices.iter().find(|x| x.spki_hash == ghost).unwrap().last_error.clone().unwrap();
        assert!(err.contains("no answer on the local network"), "{err}");
        assert!(audit_of(&d).contains("\"reason\":\"unreachable\""), "the failure takes the unreachable path, which sets the backoff");
        drop(bee_net);
    }

    /// Dials start only for group members (`Ctx::dial` is fed from the directory): a device that announces itself on
    /// the LAN and would accept us is never contacted, while a member in the same window is.
    #[test]
    fn a_non_member_on_the_lan_is_never_dialed() {
        let d = dev_with("alpha", lan());
        enable(&d, Mode::Manual);
        if let Some(why) = lan_skip(&d) {
            eprintln!("SKIPPED a_non_member_on_the_lan_is_never_dialed: {why}");
            return;
        }
        let stranger_hits = Arc::new(AtomicUsize::new(0));
        let (stranger, stranger_key, _) = tokio_block(raw_node_on(vec![d.key], Arc::new(Answer(stranger_hits.clone())), Some(crate::sync_net::MDNS_SERVICE.into())));
        let bee_hits = Arc::new(AtomicUsize::new(0));
        let (bee_net, bee_key, bee_addrs) = tokio_block(raw_node(vec![d.key], Arc::new(Answer(bee_hits.clone()))));
        add_member(&d, "bee", bee_key, bee_addrs);
        d.host.sync_now().unwrap();
        wait("the member is dialed", 15, || bee_hits.load(Ordering::SeqCst) >= 1);
        // Give discovery time to have seen the stranger; the host must still not have dialed it.
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(stranger_hits.load(Ordering::SeqCst), 0, "the stranger was contacted");
        assert!(stranger.peer(&d.key).is_none(), "the stranger holds no connection from us");
        let _ = stranger_key;
        drop((stranger, bee_net));
    }

    /// mDNS is best effort: when its setup fails the host starts anyway, says so once in the audit, and syncs by typed address.
    #[test]
    fn mdns_is_used_only_when_enabled_local_and_asked_for() {
        let svc = Some("muya-notes".to_string());
        let cfg = |enabled, network, lan_discovery| SyncConfig { enabled, network, lan_discovery, ..SyncConfig::default() };
        let local = Some(Network::Local);
        assert_eq!(lan_service(&svc, &cfg(true, local, true)), svc);
        assert_eq!(lan_service(&svc, &cfg(true, local, false)), None, "default: off");
        assert_eq!(lan_service(&svc, &cfg(true, Some(Network::Any), true)), None, "Any network never announces");
        assert_eq!(lan_service(&svc, &cfg(true, None, true)), None);
        assert_eq!(lan_service(&svc, &cfg(false, local, true)), None, "sync off");
        assert_eq!(lan_service(&None, &cfg(true, local, true)), None, "harness without a service name");
    }

    #[test]
    fn a_failing_lan_discovery_setup_does_not_stop_sync() {
        let (a, b) = (dev_with("alpha", Some("x".repeat(80))), dev("beta"));
        enable(&a, Mode::Manual);
        enable(&b, Mode::Manual);
        link(&a, &b);
        assert_eq!(audit_of(&a).matches("notes_sync.lan_discovery").count(), 1, "{}", audit_of(&a));
        put(&b, "n.md", "typed address");
        a.host.sync_now().unwrap();
        wait("a has the note", 15, || has(&a, "n.md", "typed address"));
    }

    #[test]
    fn next_interval_due_for_each_interval() {
        for n in [5u16, 10, 25, 60] {
            let ms = i64::from(n) * 60_000;
            assert!(!next_interval_due(Mode::Interval(n), 1_000, 1_000 + ms - 1), "{n} min, one ms early");
            assert!(next_interval_due(Mode::Interval(n), 1_000, 1_000 + ms), "{n} min, on time");
            assert!(next_interval_due(Mode::Interval(n), 1_000, 1_000 + 10 * ms), "{n} min, long overdue");
        }
        assert!(next_interval_due(Mode::Interval(5), 0, 10), "never synced is always due");
    }

    #[test]
    fn next_interval_due_never_for_realtime_and_manual() {
        for mode in [Mode::Realtime, Mode::Manual] {
            assert!(!next_interval_due(mode, 0, i64::MAX));
            assert!(!next_interval_due(mode, 1, 1 + 24 * 3_600_000));
        }
    }

    #[test]
    fn a_peer_cannot_teach_us_special_purpose_dial_targets() {
        let raw: Vec<String> = ["127.0.0.1:80", "[::1]:80", "169.254.169.254:80", "255.255.255.255:9", "192.168.1.7:4001", "8.8.8.8:4001", "100.64.0.9:4001", "[fd00::1]:4001", "[2001:4860:4860::8888]:4001"].map(String::from).to_vec();
        assert_eq!(clean_addrs(&raw), ["192.168.1.7:4001", "8.8.8.8:4001", "100.64.0.9:4001", "[fd00::1]:4001", "[2001:4860:4860::8888]:4001"], "loopback, link-local and broadcast are never learned");
        let dir = tempfile::tempdir().unwrap();
        let mut book = PeerBook::load(dir.path());
        book.set_addrs("p1", check_addrs(&["127.0.0.1:7000".into()]).unwrap());
        book.learn("p1", "v", &raw).unwrap();
        assert_eq!(book.dial_addrs("p1", true), ["127.0.0.1:7000", "192.168.1.7:4001", "100.64.0.9:4001", "[fd00::1]:4001"], "LAN mode dials only private learned addresses; the operator's own stay");
        assert_eq!(book.dial_addrs("p1", false).len(), 6, "internet mode keeps the public ones");

        let special: Vec<String> = ["[::ffff:0.0.0.0]:4001", "[::ffff:224.0.0.1]:4001", "0.1.2.3:4001", "240.0.0.1:4001", "192.0.0.9:4001", "[ff02::1]:4001", "[::]:4001", "[64:ff9b::7f00:1]:4001", "[2002:7f00:1::1]:4001"].map(String::from).to_vec();
        assert_eq!(clean_addrs(&special), Vec::<String>::new(), "unspecified, multicast, reserved and embedded-IPv4 prefixes are never learned");
        let mapped: Vec<String> = ["[::ffff:10.0.0.1]:4001", "[::ffff:8.8.8.8]:4001"].map(String::from).to_vec();
        assert_eq!(clean_addrs(&mapped), mapped, "mapped addresses are judged as their IPv4");
        let mut book = PeerBook::load(dir.path());
        book.learn("p2", "v", &mapped).unwrap();
        assert_eq!(book.dial_addrs("p2", true), ["[::ffff:10.0.0.1]:4001"], "a mapped private address is dialed in LAN mode, a mapped public one is not");
        let op = check_addrs(&["192.0.0.9:4001".into(), "[2002:7f00:1::1]:4001".into()]).unwrap();
        assert_eq!(op.len(), 2, "the operator's own addresses are not filtered");
    }

    #[test]
    fn peer_book_caps_addresses_and_pins_the_vault_id() {
        let many: Vec<String> = (1..=20).map(|p| format!("10.0.0.1:{}", 4000 + p)).collect();
        let mut raw = many.clone();
        raw.extend(["x".repeat(100), "no-port".into(), "0.0.0.0:5".into(), "224.0.0.1:5".into(), "10.0.0.1:0".into(), "10.0.0.1:4001".into()]);
        let cleaned = clean_addrs(&raw);
        assert_eq!(cleaned, many[..MAX_ADDRS].to_vec(), "only the first eight usable addresses, no repeats");
        assert!(check_addrs(&many[..8]).is_ok());
        assert!(check_addrs(&many[..9]).is_err(), "nine addresses are too many");
        assert!(check_addrs(&["not an address".into()]).is_err());
        assert!(check_addrs(&["0.0.0.0:1".into()]).is_err());

        let dir = tempfile::tempdir().unwrap();
        let mut book = PeerBook::load(dir.path());
        book.learn("p1", "vault-a", &raw).unwrap();
        assert_eq!(book.get("p1").learned.len(), MAX_ADDRS);
        book.learn("p1", "vault-a", &[]).unwrap();
        assert_eq!(book.get("p1").learned.len(), MAX_ADDRS, "an empty list does not erase what we know");
        assert!(book.learn("p1", "vault-b", &[]).is_err(), "another vault id is refused");
        assert!(book.blocked("p1"));
        assert!(PeerBook::load(dir.path()).blocked("p1"), "the block survives a restart");
        assert!(book.learn("p1", "vault-a", &[]).is_err(), "and stays after the right id comes back");
        book.reset("p1");
        assert!(!book.blocked("p1") && book.get("p1").vault_id.is_none());
        book.learn("p1", "vault-b", &[]).unwrap();
    }

    #[test]
    fn status_is_off_by_default() {
        let d = dev("alpha");
        wait("first publish", 5, || d.events.load(Ordering::SeqCst) > 0 || d.host.status().state == HostState::Off);
        let s = d.host.status();
        assert_eq!((s.enabled, s.state.clone(), s.local_addrs.len(), s.devices.len()), (false, HostState::Off, 0, 0));
        assert_eq!(s.stats, Stats::default());
    }

    #[test]
    fn endpoint_exists_only_while_enabled() {
        let d = dev("alpha");
        put(&d, "note.md", "hello");
        let listing = |d: &Dev| {
            let mut v: Vec<_> = std::fs::read_dir(d.vault.path()).unwrap().flatten().map(|e| (e.file_name(), e.metadata().unwrap().modified().unwrap(), e.metadata().unwrap().len())).collect();
            v.sort();
            v
        };
        let before = listing(&d);
        std::thread::sleep(Duration::from_millis(500));
        assert!(d.host.status().local_addrs.is_empty(), "off: no endpoint");

        enable(&d, Mode::Realtime);
        let addr: SocketAddr = d.host.status().local_addrs[0].parse().unwrap();
        assert_eq!(std::net::UdpSocket::bind(addr).unwrap_err().kind(), std::io::ErrorKind::AddrInUse, "on: the endpoint holds its socket");

        let mut c = d.host.config();
        c.enabled = false;
        d.host.set_config(c).unwrap();
        wait("status off", 5, || d.host.status().state == HostState::Off && d.host.status().local_addrs.is_empty());
        wait("socket released", 5, || std::net::UdpSocket::bind(addr).is_ok());
        assert_eq!(listing(&d), before, "sync never wrote into the vault");
    }

    #[test]
    fn no_watcher_while_off() {
        let d = dev("alpha");
        put(&d, "one.md", "1");
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(d.host.status().stats.claims_sent, 0, "off: an edit starts nothing");
        enable(&d, Mode::Realtime);
        put(&d, "two.md", "2");
        wait("the watcher saw the edit and claimed", 10, || d.host.status().stats.claims_sent == 1);
        let mut c = d.host.config();
        c.enabled = false;
        d.host.set_config(c).unwrap();
        put(&d, "three.md", "3");
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(d.host.status().stats.claims_sent, 1, "switched off again: no watcher");
    }

    #[test]
    fn applying_a_sync_does_not_echo_changed() {
        let (a, b) = pair(Mode::Realtime);
        wait("the first rounds are over", 15, || [&a, &b].iter().all(|d| d.host.status().stats.rounds >= 1 && d.host.status().state == HostState::Idle));
        put(&b, "from-b.md", "written on b");
        vault_changed(&b);
        wait("note reaches a", 15, || has(&a, "from-b.md", "written on b"));
        // a's own round can bring the note before b has claimed.
        wait("b claimed and a knows", 15, || b.host.status().claim_confirmed && a.host.status().active.as_deref() == Some("beta"));
        wait("a told b", 15, || b.host.status().stats.changed_received >= 1);
        vault_changed(&a);
        vault_changed(&b);
        // Long enough for any echo to travel back.
        std::thread::sleep(Duration::from_millis(1500));
        let (sa, sb) = (a.host.status(), b.host.status());
        assert_eq!(sa.stats.claims_sent, 0, "a must not take its own sync write for an edit: {sa:?}");
        // One notice goes back to the source so it adopts the new base (a round that only adopts sends none); then silence.
        assert_eq!((sa.stats.changed_sent, sb.stats.changed_received), (1, 1), "exactly one notice back, no loop: {sa:?} {sb:?}");
        assert_eq!(sa.active.as_deref(), Some("beta"), "b stays the active device");
        assert!(!sa.this_is_active && sb.this_is_active);
    }

    #[test]
    fn a_local_edit_while_passive_claims_and_notifies() {
        let (a, b) = pair(Mode::Realtime);
        put(&b, "first.md", "1");
        vault_changed(&b);
        wait("first note reaches a", 15, || has(&a, "first.md", "1"));
        // a's sync can fetch the note before b's watcher fires; b's claim then lands after a's edit and wins.
        wait("b claimed and a knows", 15, || b.host.status().claim_confirmed && a.host.status().active.as_deref() == Some("beta"));
        put(&a, "second.md", "2");
        vault_changed(&a);
        wait("second note reaches b", 15, || has(&b, "second.md", "2"));
        wait("a took over", 10, || a.host.status().this_is_active && !b.host.status().this_is_active);
        assert_eq!(b.host.status().active.as_deref(), Some("alpha"));
    }

    #[test]
    fn app_active_claims_and_the_peer_turns_passive() {
        let (a, b) = pair(Mode::Manual);
        a.host.app_active();
        wait("claim confirmed", 15, || a.host.status().claim_confirmed);
        let (sa, sb) = (a.host.status(), b.host.status());
        assert!(sa.this_is_active && !sb.this_is_active);
        assert_eq!(sb.active.as_deref(), Some("alpha"));
        assert_eq!(device(&a, &b).connection, Conn::Direct);
    }

    #[test]
    fn mass_delete_waits_for_confirm() {
        let (a, b) = pair(Mode::Manual);
        for i in 0..10 {
            put(&a, &format!("n{i}.md"), &format!("note {i}"));
        }
        b.host.sync_now().unwrap();
        wait("b has all ten", 15, || (0..10).all(|i| has(&b, &format!("n{i}.md"), &format!("note {i}"))));
        wait("first round done", 10, || b.host.status().state == HostState::Idle);
        // Only a note that a has synced itself can be deleted there; before that, b's copy is a new note to a.
        wait("a has pulled as well", 15, || device(&a, &b).last_report.is_some());
        for i in 1..10 {
            std::fs::remove_file(a.vault.path().join(format!("n{i}.md"))).unwrap();
        }
        b.host.sync_now().unwrap();
        wait("b parks the delete", 15, || device(&b, &a).needs_delete_confirm == Some(9));
        assert!((0..10).all(|i| has(&b, &format!("n{i}.md"), &format!("note {i}"))), "nothing was deleted yet");
        assert!(b.host.confirm_deletes(&a.spki, 9).is_ok());
        wait("b applied the deletes", 15, || (1..10).all(|i| !b.vault.path().join(format!("n{i}.md")).exists()));
        assert!(has(&b, "n0.md", "note 0"));
        wait("confirmation cleared", 10, || device(&b, &a).needs_delete_confirm.is_none());
        let stashed = std::fs::read_dir(b.state.path().join("versions")).unwrap().count();
        assert!(stashed > 0, "the deleted notes are in the version history");
        assert!(b.host.confirm_deletes(&a.spki, 9).is_err(), "nothing left to confirm");
    }

    #[test]
    fn vault_path_change_stops_sync_and_clears_bases() {
        let (a, b) = pair(Mode::Manual);
        put(&a, "note.md", "x");
        b.host.sync_now().unwrap();
        wait("b has the note", 15, || has(&b, "note.md", "x"));
        wait("base written", 10, || std::fs::read_dir(b.state.path()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("base-")));
        let old_id = b.host.config().vault_id;
        let addr: SocketAddr = b.host.status().local_addrs[0].parse().unwrap();

        let elsewhere = tempfile::tempdir().unwrap();
        *b.path.lock().unwrap() = Some(elsewhere.path().to_string_lossy().into_owned());
        wait("sync stops", 10, || matches!(b.host.status().state, HostState::Error(_)));
        let s = b.host.status();
        assert!(!s.enabled && s.local_addrs.is_empty(), "{s:?}");
        wait("socket released", 5, || std::net::UdpSocket::bind(addr).is_ok());
        let left: Vec<_> = std::fs::read_dir(b.state.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("base-")).collect();
        assert!(left.is_empty(), "the old base must be gone: {left:?}");
        assert_ne!(b.host.config().vault_id, old_id, "the new folder gets its own vault id");
        assert!(!SyncConfig::load(b.state.path()).enabled, "and the switch-off is saved");
        assert_eq!(std::fs::read_dir(elsewhere.path()).unwrap().count(), 0, "nothing was written into the new folder");
    }

    #[test]
    fn vault_missing_pauses_and_the_same_folder_resumes() {
        let d = dev("alpha");
        enable(&d, Mode::Manual);
        let id = d.host.config().vault_id;
        *d.path.lock().unwrap() = None;
        wait("no vault", 10, || d.host.status().state == HostState::NoVault && d.host.status().local_addrs.is_empty());
        *d.path.lock().unwrap() = Some(d.vault.path().to_string_lossy().into_owned());
        wait("idle again", 10, || d.host.status().state == HostState::Idle && !d.host.status().local_addrs.is_empty());
        assert_eq!(d.host.config().vault_id, id, "the same folder keeps its id");
        assert!(d.host.config().enabled);
    }

    #[test]
    fn a_different_vault_id_is_refused_until_the_device_is_switched_off_and_on() {
        let (a, b) = pair(Mode::Manual);
        put(&b, "old.md", "old");
        a.host.sync_now().unwrap();
        wait("a has old.md", 15, || has(&a, "old.md", "old"));
        wait("idle", 10, || a.host.status().state == HostState::Idle);

        // b's folder changes: it switches itself off, and comes back with a new vault id.
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(other.path().join(".obsidian")).unwrap();
        std::fs::write(other.path().join("other.md"), "other").unwrap();
        *b.path.lock().unwrap() = Some(other.path().to_string_lossy().into_owned());
        wait("b stops", 10, || matches!(b.host.status().state, HostState::Error(_)));
        enable(&b, Mode::Manual);
        a.host.set_device(&b.spki, true, Some(b.host.status().local_addrs)).unwrap();
        a.host.sync_now().unwrap();
        wait("a refuses", 15, || matches!(device(&a, &b).connection, Conn::Refused(_)));
        assert!(!a.vault.path().join("other.md").exists(), "nothing from the other vault was taken");

        a.host.set_device(&b.spki, false, None).unwrap();
        a.host.set_device(&b.spki, true, Some(b.host.status().local_addrs)).unwrap();
        a.host.sync_now().unwrap();
        wait("a takes the new vault's note", 15, || a.vault.path().join("other.md").exists());
    }

    #[test]
    fn a_device_removed_from_the_group_gets_nothing() {
        let (a, b) = pair(Mode::Manual);
        put(&a, "one.md", "1");
        b.host.sync_now().unwrap();
        wait("b has one.md", 15, || has(&b, "one.md", "1"));
        a.host.set_device(&b.spki, false, None).unwrap();
        put(&a, "two.md", "2");
        b.host.sync_now().unwrap();
        wait("b fails to reach a", 15, || device(&b, &a).last_error.is_some());
        assert!(!b.vault.path().join("two.md").exists(), "a removed b: nothing is served to it");
        assert!(!device(&a, &b).in_group);
    }

    #[test]
    fn set_device_validates_addresses_and_unknown_devices() {
        let d = dev("alpha");
        enable(&d, Mode::Manual);
        assert!(d.host.set_device("nobody", true, None).is_err());
        d.dir.peers.lock().unwrap().push(("peer1".into(), "x".into(), [7; 32], false));
        let nine: Vec<String> = (1..=9).map(|p| format!("10.0.0.1:{}", 4000 + p)).collect();
        assert!(d.host.set_device("peer1", true, Some(nine)).is_err());
        assert!(d.host.set_device("peer1", true, Some(vec!["junk".into()])).is_err());
        assert!(!d.host.status().devices[0].in_group, "a refused request changes nothing");
        d.host.set_device("peer1", true, Some(vec!["10.0.0.1:4000".into()])).unwrap();
        let peers: HashMap<String, PeerInfo> = serde_json::from_slice(&std::fs::read(d.state.path().join("peers.json")).unwrap()).unwrap();
        assert_eq!(peers["peer1"].addrs, vec!["10.0.0.1:4000".to_string()]);
    }

    #[test]
    fn status_read_after_a_write_shows_the_write() {
        let d = dev("alpha");
        enable(&d, Mode::Manual);
        d.dir.peers.lock().unwrap().push(("peer1".into(), "x".into(), [7; 32], false));
        for i in 0..300 {
            let on = i % 2 == 0;
            d.host.set_device("peer1", on, None).unwrap();
            assert_eq!(d.host.status().devices[0].in_group, on, "round {i}: the status read right after set_device is stale");
        }
        for i in 0..300 {
            let label = format!("label-{i}");
            d.host.set_config(SyncConfig { device_label: label.clone(), ..d.host.config() }).unwrap();
            assert_eq!(d.host.status().device_label, label, "round {i}: the status read right after set_config is stale");
        }
    }

    #[test]
    fn device_status_lists_the_operators_addresses_in_order() {
        let d = dev("alpha");
        enable(&d, Mode::Manual);
        d.dir.peers.lock().unwrap().push(("peer1".into(), "x".into(), [7; 32], false));
        d.dir.peers.lock().unwrap().push(("peer2".into(), "y".into(), [8; 32], false));
        d.host.set_device("peer1", true, Some(vec!["10.0.0.2:7000".into(), "10.0.0.3:7001".into()])).unwrap();
        let of = |s: &str| d.host.status().devices.into_iter().find(|x| x.spki_hash == s).map(|x| x.addrs);
        wait("both devices listed", 10, || of("peer2").is_some() && of("peer1").is_some());
        assert_eq!(of("peer1").unwrap(), vec!["10.0.0.2:7000".to_string(), "10.0.0.3:7001".to_string()]);
        assert!(of("peer2").unwrap().is_empty(), "no operator address: nothing listed (learned ones never are)");
    }

    #[test]
    fn audit_lines_hold_counts_and_no_names() {
        let (a, b) = pair(Mode::Manual);
        put(&a, "very-secret-title.md", "the body text");
        b.host.sync_now().unwrap();
        wait("b has the note", 15, || has(&b, "very-secret-title.md", "the body text"));
        let audit_text = || -> String {
            std::fs::read_dir(b.audit.path()).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect()
        };
        wait("a round line", 10, || audit_text().contains("notes_sync.round"));
        let text = audit_text();
        assert!(text.contains("\"taken\":1"), "{text}");
        assert!(!text.contains("secret") && !text.contains("body text") && !text.contains(".md"), "no file name or text in the audit: {text}");
    }

    #[test]
    fn a_revoke_made_elsewhere_closes_the_connection_within_a_tick() {
        let (a, b) = pair(Mode::Manual);
        b.host.sync_now().unwrap();
        wait("b is connected to a", 15, || device(&b, &a).connection == Conn::Direct);
        // The bridge's own revoke (or the classic app) edits the registry; the host is not told.
        a.dir.peers.lock().unwrap()[0].3 = false;
        wait("a closes the connection of the removed device", 10, || device(&b, &a).connection == Conn::Offline);
    }
}
