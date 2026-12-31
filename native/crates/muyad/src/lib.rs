//! `muyad` (PRD §5): one libghostty-vt terminal per ptyd session (authoritative state), re-adopted
//! from ptyd's ring + mode header whenever muyad starts; serves the app (and `muyactl`).
//!
//! Re-adopt (Faz 0 S4): attach -> replay the ring with terminal replies suppressed -> apply the
//! tracked modes -> ask ptyd for a SIGWINCH resync so programs that drew parts of their screen
//! long ago repaint them.

mod start;
pub use start::run;

use muya_core::broker::{ExtensionOp, Place};

/// App methods, broker tools and terminal commands supplied by a companion build.
pub trait Extension: Send + Sync {
    fn call(&self, method: &str, caller: rpc_bridge::Caller, params: &str) -> Option<Result<serde_json::Value, String>>;
    fn ops(&self) -> &[ExtensionOp];
    /// `caller`: the verified session or background agent, or empty.
    fn tool(&self, op: &str, args: serde_json::Value, place: Place<'_>, caller: &str) -> Result<serde_json::Value, String>;
    /// Return whether this terminal must stay out of the Mac's workspace folders.
    fn argv_in(&self, cwd: &str, argv: Vec<String>) -> Result<(Vec<String>, bool), String>;
}

pub type ExtensionOpener = fn(&std::sync::Arc<Muyad>) -> Box<dyn Extension>;

pub mod actor;
mod screen_copy;
pub mod bridge_host;
pub mod broker_host;
pub mod folder_access;
pub mod handoff;
pub mod handoff_policy;
pub mod inventory_host;
pub mod notice_host;
pub mod prompt_watch;
pub mod ready;
pub mod registry;
pub mod refresh;
pub mod restore;
pub mod rpc;
pub mod rpc_agents;
pub mod rpc_bridge;
pub mod rpc_git;
pub mod rpc_resources;
pub mod rpc_term_history;
pub mod rpc_notes_sync;
pub mod rpc_vault;
pub mod rpc_vault_notes;
pub mod vault_idle;
pub mod scheduler_host;
pub mod sync_host;
pub mod sync_net;
pub mod scrollback_host;
pub mod ssh_connect;
pub mod switchover_host;
pub mod terminals;

use actor::Cmd;
use muya_proto::{Control, Decoder, ErrorCode, Frame, Incompat, LiveSession, Role, SessionInfo, Version};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

struct Entry {
    tx: Sender<Cmd>,
    info: SessionInfo,
    /// Set while the ring is being replayed: (end_seq of the ring, modes to apply after it).
    replay: Option<(u64, String)>,
    /// One past the last output byte handed to the actor: a re-link applies only what lies beyond it.
    applied: u64,
    /// Kept across a re-link to the same ptyd process (handoff): no replay, no mode re-apply, no repaint jiggle.
    kept: bool,
    /// P1.7: a snapshot taken back from ptyd, used at `Attached` when the ring continues it.
    park: Option<(u64, Vec<u8>)>,
}

/// What the ptyd link is doing; decides whether its loss ends this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Normal,
    Handoff,
    Replacing,
}

#[derive(Debug)]
enum HandoffMsg {
    Starting,
    Refused(muya_proto::HandoffRefusal, String),
    Eof,
}

/// One item for a client's ordered-reply worker.
enum Ordered {
    Frame(Frame),
    Reply(Control),
}

/// Input frames held from the `Handoff` write until the re-link, in arrival order (§2.1 input in flight).
#[derive(Default)]
struct Held {
    frames: Vec<(u64, Vec<u8>)>,
    per_session: std::collections::HashMap<u64, usize>,
}

/// The idle-replacement spawn gate (§2.1): closed spawns wait; a gate that timed out answers them `PtydUnavailable`.
#[derive(Default)]
struct Gate {
    closed: bool,
    round: u64,
    timed_out_round: u64,
    in_flight: usize,
}

#[derive(Debug, Clone, Default)]
struct HandoffStatus {
    deferred: Option<&'static str>,
    replace_required: bool,
    last_refused: Option<String>,
    in_progress: Option<&'static str>,
}

/// Compile-time only (D11): a run-time kill switch in a shipped daemon could make an update end sessions again.
#[cfg(feature = "test-hooks")]
#[derive(Debug, Clone, Default)]
pub struct TestHooks {
    /// `MUYA_TEST_DISABLE_HANDOFF` (AC7 negative control).
    pub disable_handoff: bool,
    /// `MUYA_TEST_DISABLE_PARK` (AC42 negative control): neither park nor unpark.
    pub disable_park: bool,
    /// `MUYA_TEST_IDLE_GATE_PAUSE_MS`: between the idle decision and closing the gate (AC12 "exchange abandoned").
    pub idle_gate_pause: Duration,
    /// `MUYA_TEST_NO_SELF_STALE` (D26 negative control): a stale muyad judges and hands off as before.
    pub no_self_stale: bool,
    /// `MUYA_TEST_BEGIN_SKIPS_SUPERVISE` (D27 negative control): `upgrade.begin` does not wait for the supervisor.
    pub begin_skips_supervise: bool,
    /// `MUYA_TEST_BEGIN_EXIT_DELAY_MS`: keeps the old muyad answering after `upgrade.begin` (D28 window).
    pub begin_exit_delay: Duration,
    /// `MUYA_TEST_UPGRADE_BEGIN_DELAY_MS`: `upgrade.begin` answers this much later, as when it waits for a handoff (D27).
    pub upgrade_begin_delay: Duration,
    /// `MUYA_TEST_NO_SCROLLBACK_KEY` (AC27): no key, so nothing is written under `scrollback/`.
    pub no_scrollback_key: bool,
    /// `MUYA_TEST_DISABLE_DURABLE_RESTORE` (AC25 negative control): `restore.begin` / `restore.now` spawn nothing.
    pub disable_durable_restore: bool,
    /// `MUYA_TEST_RESTORE_CAUSE` (AC61): the cause given to the next loss instead of the boot-time comparison.
    pub restore_cause: Option<String>,
    /// `MUYA_TEST_RESTORE_SPAWN_PAUSE_MS`: each restore spawn stays in flight this long (AC63 window, parallelism bound).
    pub restore_spawn_pause: Duration,
}

/// ptyd cannot be reached (nothing listens on its socket): in practice its LaunchAgent is not
/// approved in System Settings > Login Items (PRD AC21). Carried inside an `io::Error`; the
/// request handlers turn it into [`ErrorCode::NotApproved`].
#[derive(Debug)]
pub struct PtydUnavailable(pub String);

impl std::fmt::Display for PtydUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "muya-ptyd is not reachable ({}). Approve Muya in System Settings > General > Login Items.", self.0)
    }
}

impl std::error::Error for PtydUnavailable {}

/// Distinct from [`PtydUnavailable`]: an impostor on the socket must not be reported as "approve the Login Item".
#[derive(Debug)]
pub struct PtydUnverified(pub String);

impl std::fmt::Display for PtydUnverified {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the process on the muya-ptyd socket is not a verified muya-ptyd ({})", self.0)
    }
}

impl std::error::Error for PtydUnverified {}

pub type PtydVerifier = Box<dyn Fn(&UnixStream) -> Result<muya_peer::Peer, String> + Send + Sync>;

/// True when `e` is a [`PtydUnavailable`].
pub fn is_ptyd_unavailable(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<PtydUnavailable>())
}

/// True when `e` is a [`PtydUnverified`]: the socket's process failed verification and was sent nothing.
pub fn is_ptyd_unverified(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|inner| inner.is::<PtydUnverified>())
}

/// After a start that refused an unverified ptyd peer: the first retry, doubled up to the cap, never given up.
pub const UNVERIFIED_RETRY_FIRST: Duration = Duration::from_secs(1);
pub const UNVERIFIED_RETRY_CAP: Duration = Duration::from_secs(30);

fn unavailable(why: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, PtydUnavailable(why.to_string()))
}

pub struct Muyad {
    /// The write side of the ptyd link; `None` until ptyd was reachable (see [`Muyad::ensure_link`]).
    to_ptyd: Mutex<Option<UnixStream>>,
    replies: Mutex<Option<Receiver<Control>>>,
    ptyd_path: std::path::PathBuf,
    /// Serializes link attempts.
    link_lock: Mutex<()>,
    request_lock: Mutex<()>,
    sessions: Mutex<BTreeMap<u64, Entry>>,
    pub build: String,
    /// Wall time of the last re-adopt, for `muyactl status`.
    pub readopt_ms: Mutex<u128>,
    /// Attached app clients (role App), the targets of [`Muyad::emit_event`].
    apps: Mutex<Vec<(u64, Arc<ClientOut>)>>,
    next_client: std::sync::atomic::AtomicU64,
    /// Core-logic calls (`Control::Rpc`); set once at startup, before the first client is served.
    rpc: std::sync::OnceLock<Arc<rpc::Rpc>>,
    /// Working directories of the sessions this daemon spawned: the roots the git/plan Rpc methods
    /// accept (a re-adopted session is unknown until the app pushes `workspace.set_roots`).
    spawn_cwds: Mutex<Vec<String>>,
    /// Capture-file token of each spawned session (`pty-<n>`, see `statusline`), by session id.
    /// The files of the Claude status line, by terminal; those of terminals an earlier muyad opened are found when asked for.
    status_files: Mutex<std::collections::HashMap<u64, std::path::PathBuf>>,
    spawn_count: std::sync::atomic::AtomicU64,
    /// What ptyd announced in its welcome; `None` while unlinked.
    ptyd_version: Mutex<Option<Version>>,
    /// `folder_access.probe` state: the prober of the muyad leg and the calls waiting for ptyd's result frame.
    folder_access: folder_access::FolderAccess,
    /// Set when ptyd's major differs from ours and the link runs in compatibility mode ("later",
    /// AC19): what ptyd reported (its versions and sessions). The app is told through `upgrade.status`.
    ptyd_incompat: Mutex<Option<Incompat>>,
    /// Where the resume plan is kept across the restart ("restart now", AC19).
    state_dir: Mutex<Option<std::path::PathBuf>>,
    gateway: std::sync::OnceLock<Arc<muya_core::gateway::downstream::Gateway>>,
    /// Finds the Claude session id of each live session; defaults to `claude agents --json`.
    claude_ids: std::sync::OnceLock<ClaudeIds>,
    /// Runs after an accepted `Upgrade` once its reply is written (the binary exits so launchd
    /// starts the new build). Unset (tests driving the library) = sessions end, the process stays.
    on_upgrade: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// An upgrade is under way: a second one is refused, ptyd going away is expected.
    upgrading: std::sync::atomic::AtomicBool,
    /// The first planned exit's reply, handed to a second caller (D27).
    begin_result: Mutex<Option<serde_json::Value>>,
    /// Random, fixed for the life of this process: the app tells an old muyad from its successor by it (D28).
    instance: String,
    /// Permission prompts while no app is attached (AC12); unset = off.
    prompt_watch: std::sync::OnceLock<Arc<prompt_watch::PromptWatch>>,
    refresh: refresh::Refresh,
    notices: notice_host::Tabs,
    /// Names of the terminals the MCP broker opened (`open_terminal`), by session id.
    term_names: Mutex<std::collections::HashMap<u64, String>>,
    ptyd_verifier: std::sync::OnceLock<PtydVerifier>,
    ptyd_unverified: std::sync::atomic::AtomicBool,
    /// Status probes after an unverified verdict: next allowed try and the current wait (O4 backoff).
    probe_gate: Mutex<Option<(Instant, Duration)>>,
    probe_lock: Mutex<()>,
    /// Bumped per link attempt; only the established link's reader may act on its end.
    link_gen: AtomicU64,
    established_gen: AtomicU64,
    /// The link whose list and uuid adoption finished (`sessions.registry.ptyd_linked`).
    adopted_gen: AtomicU64,
    ptyd_facts: Mutex<Option<handoff::PtydFacts>>,
    phase: Mutex<Phase>,
    handoff_tx: Mutex<Option<Sender<HandoffMsg>>>,
    held: Mutex<Option<Held>>,
    /// Runs when the ptyd link ends outside a handoff (default: exit with the code, launchd restarts muyad).
    on_link_lost: std::sync::OnceLock<Box<dyn Fn(i32) + Send + Sync>>,
    sibling_path: Mutex<Option<std::path::PathBuf>>,
    sibling_cache: Mutex<Option<handoff::Sibling>>,
    policy: Mutex<handoff_policy::Policy>,
    status: Mutex<HandoffStatus>,
    handoffs_sent: AtomicU64,
    replace_jobs_sent: AtomicU64,
    supervise_lock: Mutex<()>,
    kick: (Mutex<bool>, Condvar),
    gate: (Mutex<Gate>, Condvar),
    replace_requested: AtomicBool,
    replace_acked: AtomicBool,
    app_minors: Mutex<std::collections::HashMap<u64, u16>>,
    /// P2.1: loaded with the state dir; `None` without one (library tests).
    registry: Mutex<Option<Arc<registry::Registry>>>,
    scrollback: std::sync::OnceLock<Arc<scrollback_host::Hub>>,
    /// Set by `start_persistence`; the first link runs the scrollback GC once ptyd has said what it holds (P3.4).
    gc_pending: AtomicBool,
    gc_result: Mutex<Option<scrollback_host::Gc>>,
    /// How the ptyd link last ended: the D18 reference while this process keeps running.
    link_end: Mutex<Option<registry::LinkEnd>>,
    /// What the last link's reconciliation left pending (the restore engine's input, P2.2).
    last_reconciled: Mutex<Option<registry::Reconciled>>,
    restore: Mutex<restore::Runtime>,
    /// The app's `prefs.json` (`resumeOnLaunch`, AS8); `None` = no opt-out is read.
    prefs_path: Mutex<Option<std::path::PathBuf>>,
    /// D19: this start failed a `started` handoff record, so a loss found by the first link is `handoff_failed`.
    handoff_failed_at_start: AtomicBool,
    #[cfg(feature = "test-hooks")]
    hooks: Mutex<TestHooks>,
}

/// Maps a session id to the Claude session id running inside it.
pub type ClaudeIds = Box<dyn Fn(&[SessionInfo]) -> BTreeMap<u64, (String, Option<String>)> + Send + Sync>;

/// File name of the resume plan inside the state dir.
pub const RESUME_PLAN_FILE: &str = "resume-plan.json";

impl Muyad {
    /// Connects to ptyd, says hello, re-adopts every live session.
    pub fn connect(ptyd: &std::path::Path, build: &str) -> io::Result<Arc<Self>> {
        let me = Self::offline(ptyd, build);
        me.ensure_link()?;
        Ok(me)
    }

    /// A muyad that is not linked to ptyd yet. Every request that needs ptyd tries to link first
    /// and answers [`PtydUnavailable`] (-> [`ErrorCode::NotApproved`]) while ptyd is unreachable,
    /// so approving the LaunchAgent later works without restarting muyad (AC21).
    pub fn offline(ptyd: &std::path::Path, build: &str) -> Arc<Self> {
        Arc::new(Self {
            to_ptyd: Mutex::new(None),
            replies: Mutex::new(None),
            ptyd_path: ptyd.to_owned(),
            link_lock: Mutex::new(()),
            request_lock: Mutex::new(()),
            sessions: Mutex::new(BTreeMap::new()),
            build: build.to_owned(),
            readopt_ms: Mutex::new(0),
            apps: Mutex::new(Vec::new()),
            next_client: std::sync::atomic::AtomicU64::new(1),
            rpc: std::sync::OnceLock::new(),
            spawn_cwds: Mutex::new(Vec::new()),
            status_files: Mutex::new(Default::default()),
            spawn_count: std::sync::atomic::AtomicU64::new(1),
            ptyd_version: Mutex::new(None),
            folder_access: Default::default(),
            ptyd_incompat: Mutex::new(None),
            state_dir: Mutex::new(None),
            gateway: std::sync::OnceLock::new(),
            claude_ids: std::sync::OnceLock::new(),
            on_upgrade: std::sync::OnceLock::new(),
            upgrading: std::sync::atomic::AtomicBool::new(false),
            begin_result: Mutex::new(None),
            instance: random_instance(),
            prompt_watch: std::sync::OnceLock::new(),
            refresh: Default::default(),
            notices: Default::default(),
            term_names: Mutex::new(Default::default()),
            ptyd_verifier: std::sync::OnceLock::new(),
            ptyd_unverified: std::sync::atomic::AtomicBool::new(false),
            probe_gate: Mutex::new(None),
            probe_lock: Mutex::new(()),
            link_gen: AtomicU64::new(0),
            established_gen: AtomicU64::new(0),
            adopted_gen: AtomicU64::new(0),
            ptyd_facts: Mutex::new(None),
            phase: Mutex::new(Phase::Normal),
            handoff_tx: Mutex::new(None),
            held: Mutex::new(None),
            on_link_lost: std::sync::OnceLock::new(),
            sibling_path: Mutex::new(None),
            sibling_cache: Mutex::new(None),
            policy: Mutex::new(handoff_policy::Policy::compiled()),
            status: Mutex::new(HandoffStatus::default()),
            handoffs_sent: AtomicU64::new(0),
            replace_jobs_sent: AtomicU64::new(0),
            supervise_lock: Mutex::new(()),
            kick: (Mutex::new(false), Condvar::new()),
            gate: (Mutex::new(Gate::default()), Condvar::new()),
            replace_requested: AtomicBool::new(false),
            replace_acked: AtomicBool::new(false),
            app_minors: Mutex::new(Default::default()),
            registry: Mutex::new(None),
            scrollback: std::sync::OnceLock::new(),
            gc_pending: AtomicBool::new(false),
            gc_result: Mutex::new(None),
            link_end: Mutex::new(None),
            last_reconciled: Mutex::new(None),
            restore: Mutex::new(restore::Runtime::default()),
            prefs_path: Mutex::new(None),
            handoff_failed_at_start: AtomicBool::new(false),
            #[cfg(feature = "test-hooks")]
            hooks: Mutex::new(TestHooks::default()),
        })
    }

    pub fn set_ptyd_verifier(&self, v: PtydVerifier) {
        let _ = self.ptyd_verifier.set(v);
    }

    pub fn ptyd_unverified(&self) -> bool {
        self.ptyd_unverified.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Retries the link in the background with a capped backoff; each try goes through [`Muyad::ensure_link`], so the
    /// peer is verified again before any byte is written. Ends once linked.
    pub fn retry_link_backoff(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("ptyd-relink".into()).spawn(move || {
            let mut wait = UNVERIFIED_RETRY_FIRST;
            loop {
                std::thread::sleep(wait);
                let Some(m) = weak.upgrade() else { return };
                if m.is_linked() {
                    return;
                }
                if m.phase() != Phase::Normal || m.upgrading.load(Ordering::SeqCst) {
                    continue;
                }
                match m.ensure_link() {
                    Ok(()) => {
                        eprintln!("muyad: linked to a verified ptyd (retry interval was {} s)", wait.as_secs());
                        return;
                    }
                    Err(_) => wait = (wait * 2).min(UNVERIFIED_RETRY_CAP),
                }
            }
        });
    }

    /// The link try behind status answers (`upgrade.status`, `List`), which any accepted peer may send at any rate.
    /// After an unverified verdict it retries no faster than the O4 backoff; concurrent callers share one try.
    pub fn probe_link(self: &Arc<Self>) -> bool {
        if self.is_linked() {
            return true;
        }
        // Waits for a running try (a List must answer ptyd's sessions, not an empty list), then reads its outcome.
        let _one = self.probe_lock.lock().unwrap();
        if self.is_linked() {
            return true;
        }
        if self.probe_gate.lock().unwrap().is_some_and(|(next, _)| Instant::now() < next) {
            return false;
        }
        let r = self.ensure_link();
        let mut gate = self.probe_gate.lock().unwrap();
        *gate = match &r {
            Err(e) if is_ptyd_unverified(e) => {
                let wait = gate.map_or(UNVERIFIED_RETRY_FIRST, |(_, w)| (w * 2).min(UNVERIFIED_RETRY_CAP));
                Some((Instant::now() + wait, wait))
            }
            _ => None,
        };
        r.is_ok()
    }

    /// Whether the ptyd link is up.
    pub fn is_linked(&self) -> bool {
        self.to_ptyd.lock().unwrap().is_some()
    }

    /// Links to ptyd if not yet: connect, hello, re-adopt every live session. `PtydUnavailable`
    /// when nothing listens on ptyd's socket.
    pub fn ensure_link(self: &Arc<Self>) -> io::Result<()> {
        let _attempt = self.link_lock.lock().unwrap();
        if self.is_linked() {
            return Ok(());
        }
        let req = self.request_lock.lock().unwrap();
        self.link_held(&req)
    }

    /// The link itself; the caller holds `link_lock` and `request_lock` (a handoff re-links while holding both).
    fn link_held(self: &Arc<Self>, req: &MutexGuard<'_, ()>) -> io::Result<()> {
        let started = std::time::Instant::now();
        let prev_pid = self.ptyd_facts.lock().unwrap().as_ref().map(|f| f.pid);
        // First with our own version; when ptyd's major differs it answers a typed error that names the
        // hello it still understands, and we link in compatibility mode with that ("later", AC19). The
        // link only ever carries the messages every minor knows (spawn/list/attach/resize/resync/
        // signal/close + raw input), so it is safe by construction.
        let mut hello = muya_proto::hello(Role::Muyad, &self.build);
        let mut peer = None;
        for attempt in 0..2 {
            let mut stream = UnixStream::connect(&self.ptyd_path).map_err(|e| {
                // Nothing listens: no unverified peer is left to report (the flag is status only, never trust).
                if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) {
                    self.ptyd_unverified.store(false, std::sync::atomic::Ordering::SeqCst);
                }
                unavailable(e)
            })?;
            // Verified before the first byte is written: an unverified peer is sent neither hello nor Upgrade/Close.
            let verdict = match self.ptyd_verifier.get() {
                Some(v) => v(&stream),
                None => handoff_policy::verify_ptyd_peer(&stream),
            };
            if let Err(why) = verdict {
                self.ptyd_unverified.store(true, std::sync::atomic::Ordering::SeqCst);
                eprintln!("muyad: not linking to ptyd: {why}");
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, PtydUnverified(why)));
            }
            self.ptyd_unverified.store(false, std::sync::atomic::Ordering::SeqCst);
            peer = handoff::PtydFacts::read(&stream);
            muya_proto::tune_link(std::os::fd::AsRawFd::as_raw_fd(&stream));
            stream.write_all(&Frame::Control(hello.clone()).encode())?;
            let reader = stream.try_clone()?;
            let (reply_tx, reply_rx) = channel();
            let generation = self.link_gen.fetch_add(1, Ordering::SeqCst) + 1;
            *self.replies.lock().unwrap() = Some(reply_rx);
            *self.to_ptyd.lock().unwrap() = Some(stream);
            let weak = Arc::downgrade(self);
            std::thread::Builder::new().name("ptyd-reader".into()).spawn(move || read_ptyd(reader, weak, reply_tx, generation))?;
            let welcome = self.replies.lock().unwrap().as_ref().map(|r| r.recv_timeout(Duration::from_secs(5)));
            // Not linked after all: forget the half-open link.
            let forget = || {
                *self.to_ptyd.lock().unwrap() = None;
                *self.replies.lock().unwrap() = None;
            };
            match welcome {
                Some(Ok(Control::Welcome { major, minor, server_build })) => {
                    *self.ptyd_version.lock().unwrap() = Some(Version { major, minor, build: server_build });
                    if attempt == 0 {
                        *self.ptyd_incompat.lock().unwrap() = None;
                    }
                    self.established_gen.store(generation, Ordering::SeqCst);
                    break;
                }
                Some(Ok(Control::Error { code: ErrorCode::Incompatible, detail: Some(d), .. })) if attempt == 0 => {
                    forget();
                    hello = Control::Hello { major: d.speak.major, minor: d.speak.minor, role: Role::Muyad, build: self.build.clone() };
                    eprintln!("muyad: ptyd {} speaks protocol {}.{}; linking in compatibility mode", d.daemon.build, d.daemon.major, d.daemon.minor);
                    *self.ptyd_incompat.lock().unwrap() = Some(*d);
                }
                other => {
                    forget();
                    return Err(match other {
                        Some(Ok(other)) => io::Error::other(format!("ptyd refused: {other:?}")),
                        _ => io::Error::other("ptyd did not answer hello"),
                    });
                }
            }
        }
        let (minor, build) = {
            let v = self.ptyd_version.lock().unwrap();
            let v = v.as_ref();
            let compat = self.ptyd_incompat.lock().unwrap().is_some();
            (v.map_or(0, |v| if compat { 0 } else { v.minor }), v.map_or_else(String::new, |v| v.build.clone()))
        };
        let facts = peer.map(|(pid, cdhash)| {
            let path = handoff::pid_path(pid);
            let image = path.as_deref().and_then(handoff::file_id);
            handoff::PtydFacts { pid, path, image, cdhash, minor, build }
        });
        let same_process = prev_pid.is_some() && prev_pid == facts.as_ref().map(|f| f.pid);
        let ptyd_pid = facts.as_ref().map(|f| f.pid);
        *self.ptyd_facts.lock().unwrap() = facts;
        if let Some(r) = self.registry() {
            r.set_ptyd(ptyd_pid);
        }
        let Control::Sessions { mut sessions } = self.request_held(req, Control::List)? else { return Err(io::Error::other("bad list reply")) };
        self.reconcile_registry(&mut sessions);
        self.gc_after_first_link(&sessions);
        let ids = self.reconcile(req, sessions, same_process, minor)?;
        self.attach_all_held(req, &ids)?;
        self.adopted_gen.store(self.established_gen.load(Ordering::SeqCst), Ordering::SeqCst);
        *self.readopt_ms.lock().unwrap() = started.elapsed().as_millis();
        self.kick();
        Ok(())
    }

    /// Terminals of the same ptyd process are kept (a handoff); others are re-adopted, from a parked snapshot when ptyd
    /// holds one. Exited terminals ptyd no longer lists keep showing their last output (D18) until an id is reused.
    fn reconcile(self: &Arc<Self>, req: &MutexGuard<'_, ()>, listed: Vec<SessionInfo>, same_process: bool, minor: u16) -> io::Result<Vec<u64>> {
        let mut ids = Vec::new();
        let mut fresh = Vec::new();
        {
            let mut table = self.sessions.lock().unwrap();
            let listed_ids: std::collections::BTreeSet<u64> = listed.iter().map(|s| s.id).collect();
            table.retain(|id, e| {
                let keep = listed_ids.contains(id) || e.info.exited.is_some();
                if !keep {
                    let _ = e.tx.send(Cmd::Stop);
                }
                keep
            });
            for info in listed {
                match table.get_mut(&info.id) {
                    Some(e) if same_process && e.info.pid == info.pid => {
                        e.kept = true;
                        e.replay = None;
                        if e.info.uuid.is_none() {
                            e.info.uuid = info.uuid.clone();
                        }
                        ids.push(info.id);
                    }
                    _ => fresh.push(info),
                }
            }
        }
        let park_on = minor >= muya_proto::MINOR_HANDOFF && !self.hook_disable_park();
        for info in fresh {
            let park = match (&info.uuid, park_on) {
                (Some(uuid), true) => match self.request_held(req, Control::Unpark { uuid: uuid.clone() }) {
                    Ok(Control::Parked { seq, snapshot }) => muya_proto::b64_decode(&snapshot).map(|d| (seq, d)),
                    _ => None,
                },
                _ => None,
            };
            let parked = park.is_some();
            // P2.5: read before this actor's first base replaces the file; the `Attached` contiguity check decides.
            let park = match (park, &info.uuid) {
                (None, Some(uuid)) if minor >= muya_proto::MINOR_HANDOFF => self.stored_output(uuid),
                (p, _) => p,
            };
            ids.push(info.id);
            let stored = !parked && park.is_some();
            self.start_actor(info, true, None)?;
            if parked {
                eprintln!("muyad: session {}: took back its parked snapshot", ids[ids.len() - 1]);
            }
            if stored {
                eprintln!("muyad: session {}: took back its stored output", ids[ids.len() - 1]);
            }
            if let Some(p) = park
                && let Some(e) = self.sessions.lock().unwrap().get_mut(&ids[ids.len() - 1])
            {
                e.park = Some(p);
            }
        }
        Ok(ids)
    }

    /// Installs the handler of `Control::Rpc` (once).
    pub fn set_rpc(&self, r: rpc::Rpc) {
        let _ = self.rpc.set(Arc::new(r));
    }

    /// One request to ptyd and its reply (serialized: ptyd answers in order).
    pub fn request(self: &Arc<Self>, c: Control) -> io::Result<Control> {
        self.ensure_link()?;
        self.request_linked(c)
    }

    /// [`Muyad::request`] on an established link.
    fn request_linked(&self, c: Control) -> io::Result<Control> {
        let g = self.request_lock.lock().unwrap();
        self.request_held(&g, c)
    }

    fn request_held(&self, _req: &MutexGuard<'_, ()>, c: Control) -> io::Result<Control> {
        self.write_ptyd(&Frame::Control(c).encode())?;
        let replies = self.replies.lock().unwrap();
        let replies = replies.as_ref().ok_or_else(|| unavailable("link lost"))?;
        replies.recv_timeout(Duration::from_secs(10)).map_err(|_| io::Error::other("ptyd did not answer"))
    }

    fn write_ptyd(&self, bytes: &[u8]) -> io::Result<()> {
        self.to_ptyd.lock().unwrap().as_mut().ok_or_else(|| unavailable("not linked"))?.write_all(bytes)
    }

    /// `false` = refused (`Busy`): held input for this session would exceed `HELD_INPUT_MAX`; nothing was taken.
    fn send_input(&self, session: u64, data: Vec<u8>) -> bool {
        if data.is_empty() {
            return true;
        }
        let mut held = self.held.lock().unwrap();
        if let Some(h) = held.as_mut() {
            let n = h.per_session.entry(session).or_default();
            if *n + data.len() > handoff::HELD_INPUT_MAX {
                return false;
            }
            *n += data.len();
            h.frames.push((session, data));
            return true;
        }
        let _ = self.write_ptyd(&Frame::Input { session, data }.encode());
        true
    }

    pub(crate) fn input_is_held(&self) -> bool {
        self.held.lock().unwrap().is_some()
    }

    /// As `send_input`, but `false` instead of holding it: it would arrive when nothing about the tab is known any more.
    pub(crate) fn send_now(&self, session: u64, data: Vec<u8>) -> bool {
        let held = self.held.lock().unwrap();
        held.is_none() && self.write_ptyd(&Frame::Input { session, data }.encode()).is_ok()
    }

    /// Ends holding; `deliver` writes what was held, in order, before any later input can pass.
    fn release_held(&self, deliver: bool) {
        let mut held = self.held.lock().unwrap();
        if let Some(h) = held.take() {
            let n = h.frames.len();
            if deliver {
                for (session, data) in h.frames {
                    let _ = self.write_ptyd(&Frame::Input { session, data }.encode());
                }
            }
            eprintln!("muyad: {} {n} held input frames", if deliver { "delivered" } else { "dropped" });
        }
    }

    /// Starts the actor for a session, then attaches to ptyd (header and ring arrive on the
    /// reader thread, in order, after the entry exists).
    fn adopt(self: &Arc<Self>, info: SessionInfo, replaying: bool, preload: Option<Vec<u8>>) -> io::Result<()> {
        let id = info.id;
        self.start_actor(info, replaying, preload)?;
        self.attach_all(&[id])
    }

    /// Attaches to many sessions with one write; ptyd answers in order.
    fn attach_all(&self, ids: &[u64]) -> io::Result<()> {
        let g = self.request_lock.lock().unwrap();
        self.attach_all_held(&g, ids)
    }

    fn attach_all_held(&self, _req: &MutexGuard<'_, ()>, ids: &[u64]) -> io::Result<()> {
        let mut batch = Vec::new();
        for id in ids {
            batch.extend(Frame::Control(Control::Attach { id: *id }).encode());
        }
        self.write_ptyd(&batch)?;
        let replies = self.replies.lock().unwrap();
        let replies = replies.as_ref().ok_or_else(|| unavailable("link lost"))?;
        for id in ids {
            match replies.recv_timeout(Duration::from_secs(10)) {
                Ok(Control::Attached { .. }) => {}
                Ok(other) => return Err(io::Error::other(format!("attach {id}: {other:?}"))),
                Err(_) => return Err(io::Error::other(format!("attach {id}: ptyd did not answer"))),
            }
        }
        Ok(())
    }

    /// Creates the session's actor and registry entry (no attach yet). `preload` (P2.5) is stored output fed under the
    /// reply gate before anything the new program prints; the gate opens again before its own output arrives.
    fn start_actor(self: &Arc<Self>, info: SessionInfo, replaying: bool, preload: Option<Vec<u8>>) -> io::Result<()> {
        let (tx, rx) = channel();
        let replaying = replaying || preload.is_some();
        let (id, pid, cols, rows) = (info.id, info.pid, info.cols, info.rows);
        let persist = match (self.scrollback.get(), &info.uuid) {
            (Some(hub), Some(uuid)) => Some(actor::Persist { hub: hub.clone(), uuid: uuid.clone() }),
            _ => None,
        };
        let weak = Arc::downgrade(self);
        std::thread::Builder::new().name(format!("session-{id}")).spawn(move || {
            let to_pty = move |data: &[u8]| {
                if let Some(me) = weak.upgrade() {
                    me.send_input(id, data.to_vec());
                }
            };
            actor::run(id, pid, cols, rows, rx, to_pty, replaying, persist);
        })?;
        if let Some(data) = preload {
            let _ = tx.send(Cmd::Restore { seq: 0, data });
            let _ = tx.send(Cmd::Replayed { modes: String::new() });
        }
        if let Some(status) = info.exited {
            let _ = tx.send(Cmd::Exited(status));
        }
        self.watch_prompts(&tx);
        self.sessions.lock().unwrap().insert(id, Entry { tx, info, replay: None, applied: 0, kept: false, park: None });
        Ok(())
    }

    /// Hooks the prompt watcher into a session as a screen-only sink (no output frames, so no cost
    /// while the screen does not change).
    fn watch_prompts(&self, tx: &Sender<Cmd>) {
        let Some(watch) = self.prompt_watch.get() else { return };
        let watch = watch.clone();
        let sink: actor::Sink = Arc::new(move |f: &Frame| {
            if let Frame::Control(Control::Screen { id, state }) = f {
                watch.screen(*id, state);
            }
            true
        });
        let (reply, _) = channel();
        let _ = tx.send(Cmd::Detach { key: usize::MAX, sink, reply });
    }

    /// Turns on permission-prompt handling for the sessions that exist now and every later one.
    pub fn enable_prompt_watch(self: &Arc<Self>, cfg: prompt_watch::PromptConfig) {
        let (w1, w2) = (Arc::downgrade(self), Arc::downgrade(self));
        let watch = prompt_watch::PromptWatch::new(
            cfg,
            move |id, data| {
                if let Some(me) = w1.upgrade() {
                    me.notices.key(id, data.contains(&b'\r'));
                    me.send_input(id, data);
                }
            },
            move || w2.upgrade().is_none_or(|me| !me.apps.lock().unwrap().is_empty()),
        );
        if self.prompt_watch.set(watch).is_err() {
            return;
        }
        let existing: Vec<(u64, Sender<Cmd>)> = self.sessions.lock().unwrap().iter().map(|(i, e)| (*i, e.tx.clone())).collect();
        for (_, tx) in existing {
            self.watch_prompts(&tx);
        }
    }

    fn actor(&self, id: u64) -> Option<Sender<Cmd>> {
        self.sessions.lock().unwrap().get(&id).map(|e| e.tx.clone())
    }

    fn ask<T>(&self, id: u64, make: impl FnOnce(Sender<T>) -> Cmd) -> Option<T> {
        let (tx, rx) = channel();
        self.actor(id)?.send(make(tx)).ok()?;
        rx.recv_timeout(Duration::from_secs(5)).ok()
    }

    pub fn sessions(&self) -> Vec<SessionInfo> {
        self.sessions.lock().unwrap().values().map(|e| e.info.clone()).collect()
    }

    /// Types `text` into a live session and submits it: Enter follows 150 ms later as its own key press,
    /// because one chunk would let a TUI take the Enter for part of a paste (what the app's "Scheduled
    /// Prompt" does too). Err = the session is not running.
    pub fn type_line(self: &Arc<Self>, id: u64, text: &str) -> Result<(), String> {
        let live = self.sessions.lock().unwrap().get(&id).map(|e| e.info.exited.is_none());
        match live {
            Some(true) => {}
            _ => return Err("not running".into()),
        }
        let typing = self.notices.typing(id);
        self.notices.key(id, true);
        self.send_input(id, text.as_bytes().to_vec());
        let me = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            me.send_input(id, b"\r".to_vec());
            drop(typing);
        });
        Ok(())
    }

    /// What Claude's status line last said in this terminal.
    pub fn status_of(&self, id: u64) -> Option<serde_json::Value> {
        use muya_core::statusline as sl;
        crate::rpc_resources::ensure_statusline();
        let known = self.status_files.lock().unwrap().get(&id).cloned();
        if let Some(f) = known {
            return sl::read_file(&f);
        }
        let info = self.sessions.lock().unwrap().get(&id).map(|e| e.info.clone())?;
        let live = info.uuid.as_deref().and_then(sl::live_file).filter(|f| f.exists());
        // An older Muya named the file after itself; only the programs in that terminal still know the name.
        let file = live.or_else(|| {
            let agent = muya_core::cli_version::agent_in(info.pid, "claude")?;
            let f = std::path::PathBuf::from(muya_core::cli_version::env_of(agent.pid, "MUYA_STATUS_FILE")?);
            sl::is_status_file(&f).then(|| {
                sl::remember(&f);
                f
            })
        })?;
        self.status_files.lock().unwrap().insert(id, file.clone());
        sl::read_file(&file)
    }

    /// Working directories of the sessions spawned through this daemon (bounded list).

    pub fn spawn_cwds(&self) -> Vec<String> {
        self.spawn_cwds.lock().unwrap().clone()
    }

    /// Session ids of every live session (peers inside them are refused on the client socket).
    pub fn session_sids(&self) -> Vec<i32> {
        self.sessions.lock().unwrap().values().map(|e| e.info.pid).collect()
    }

    pub fn spawn(self: &Arc<Self>, argv: Vec<String>, cwd: String, env: Vec<(String, String)>, cols: u16, rows: u16) -> io::Result<(u64, i32)> {
        self.spawn_as(None, argv, cwd, env, cols, rows)
    }

    /// [`Muyad::spawn`] under a given UUID (a restore keeps its old one, D4); `None` mints a new one.
    pub fn spawn_as(self: &Arc<Self>, uuid: Option<String>, argv: Vec<String>, cwd: String, env: Vec<(String, String)>, cols: u16, rows: u16) -> io::Result<(u64, i32)> {
        self.spawn_with(uuid, argv, cwd, env, cols, rows, None)
    }

    /// [`Muyad::spawn_as`] with stored output shown above the new program (P2.5 restore).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spawn_with(self: &Arc<Self>, uuid: Option<String>, argv: Vec<String>, cwd: String, env: Vec<(String, String)>, cols: u16, rows: u16, preload: Option<Vec<u8>>) -> io::Result<(u64, i32)> {
        let (argv, extension_folder) = match self.rpc.get().and_then(|r| r.extension()) {
            Some(extension) => extension.argv_in(&cwd, argv).map_err(io::Error::other)?,
            None => (argv, false),
        };
        muya_core::agent_setup::before_tab(&argv);
        let (argv, mut env) = session_command(argv, env);
        // Per-terminal zsh history (term_history) and the Claude status-line capture file, as the Tauri
        // app's pty.rs sets them up. Both are optional: a failure leaves the terminal as it was.
        let n = self.spawn_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let key = format!("t{}-{n}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()));
        let shell = argv.first().cloned().unwrap_or_default();
        let name = std::path::Path::new(&cwd).file_name().map(|s| s.to_string_lossy().into_owned());
        env.extend(muya_core::term_history::spawn_env(&key, name.as_deref(), Some(&cwd), &shell));
        crate::rpc_resources::ensure_statusline();
        // D4: minted here; ptyd stores it opaquely and returns it after a handoff or a muyad restart.
        let uuid = uuid.unwrap_or_else(|| muya_proto::uuid_v4_from(rand::random::<[u8; 16]>()));
        let tapped = muya_core::statusline::live_file(&uuid);
        if let Some(f) = &tapped {
            // A restored terminal has its old uuid: what its last Claude said is over.
            let _ = std::fs::remove_file(f);
            env.push(("MUYA_STATUS_FILE".into(), f.to_string_lossy().into_owned()));
        }
        self.enter_gate()?;
        let _in_flight = GateTicket(self);
        match self.request(Control::Spawn { argv, cwd: cwd.clone(), env, cols, rows, uuid: Some(uuid.clone()) })? {
            Control::Spawned { id, pid } => {
                // Read after `request` linked: a spawn may itself be the first link.
                let tracked = self.ptyd_keeps_uuids();
                if let Some(f) = tapped {
                    self.status_files.lock().unwrap().insert(id, f);
                }
                // P3.5: a pre-1.4 ptyd drops the uuid, so only a durable record keeps it across a muyad restart.
                let recorded = match self.registry() {
                    Some(r) if tracked || !r.unreadable() => {
                        r.on_spawn_started(&uuid, id, pid, registry::pid_start_time(pid), &cwd);
                        true
                    }
                    _ => false,
                };
                let uuid = (tracked || recorded).then_some(uuid);
                self.adopt(SessionInfo { id, pid, cols, rows, end_seq: 0, exited: None, cwd: cwd.clone(), uuid }, false, preload)?;
                if !extension_folder {
                    let mut cwds = self.spawn_cwds.lock().unwrap();
                    if !cwds.contains(&cwd) && cwds.len() < 256 {
                        cwds.push(cwd);
                    }
                }
                Ok((id, pid))
            }
            Control::Error { message, .. } => Err(io::Error::other(message)),
            other => Err(io::Error::other(format!("{other:?}"))),
        }
    }

    /// Sends an event to every attached app client. Err when no app is attached (the event is
    /// dropped; the broker tells the agent). Clients whose socket fails are forgotten.
    pub fn emit_event(&self, name: &str, payload: &serde_json::Value) -> Result<(), String> {
        let bytes = Frame::Control(Control::Event { name: name.to_owned(), payload: payload.to_string() })
            .try_encode()
            .map_err(|n| format!("event {name} is too large ({n} bytes, limit {})", muya_proto::MAX_FRAME))?;
        fan_out(&self.apps, &bytes)
    }

    /// Serves one app/muyactl connection (peer already verified); `caller` ([`caller_for`]) gates its rpc calls.
    pub fn serve(self: &Arc<Self>, stream: UnixStream, caller: rpc_bridge::Caller) {
        let mut registered = None;
        self.serve_inner(stream, caller, &mut registered);
        if let Some(cid) = registered {
            self.apps.lock().unwrap().retain(|(id, _)| *id != cid);
            self.app_minors.lock().unwrap().remove(&cid);
        }
    }

    fn serve_inner(self: &Arc<Self>, stream: UnixStream, caller: rpc_bridge::Caller, registered: &mut Option<u64>) {
        let Ok(mut reader) = stream.try_clone() else { return };
        muya_proto::tune_link(std::os::fd::AsRawFd::as_raw_fd(&stream));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        let out = ClientOut::new(stream);
        let send = |f: &Frame| out.write(&f.encode());
        let mut dec = Decoder::default();
        let mut buf = vec![0u8; 64 * 1024];
        let mut role: Option<Role> = None;
        let mut announced = 0u16;
        // Running rpc calls of this connection, so `RpcCancel` can stop one.
        let cancels: Arc<Mutex<std::collections::HashMap<u64, Arc<std::sync::atomic::AtomicBool>>>> = Arc::default();
        let mut worker: Option<std::sync::mpsc::SyncSender<Ordered>> = None;
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            dec.push(&buf[..n]);
            loop {
                let frame = match dec.next_frame() {
                    Ok(Some(f)) => f,
                    Ok(None) => break,
                    // A message this build does not know (a peer of another major, AC19): the frame was
                    // consumed whole, so the stream is still in step. Answer and carry on.
                    Err(muya_proto::DecodeError::Json(why)) if role.is_some() => {
                        let e = Control::Error { code: ErrorCode::BadRequest, message: format!("unknown message: {why}"), detail: None };
                        let sent = match &worker {
                            Some(w) => w.send(Ordered::Reply(e)).is_ok(),
                            None => send(&Frame::Control(e)),
                        };
                        if !sent {
                            return;
                        }
                        continue;
                    }
                    Err(_) => return,
                };
                let Some(r) = role else {
                    let Frame::Control(hello) = &frame else { return };
                    let reply = muya_proto::negotiate_with(hello, &self.build, || self.live_sessions());
                    let allowed = matches!(hello, Control::Hello { role: Role::App | Role::Muyactl, .. });
                    let welcome = matches!(reply, Control::Welcome { .. });
                    // Registered before Welcome so an event emitted once the app holds Welcome reaches it; the events
                    // queue until Welcome is written, so Welcome stays the first frame.
                    let events = (welcome && matches!(hello, Control::Hello { role: Role::App, .. })).then(|| {
                        let cid = self.next_client.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let rx = out.open_events();
                        self.apps.lock().unwrap().push((cid, out.clone()));
                        self.app_minors.lock().unwrap().insert(cid, muya_proto::hello_minor(hello));
                        *registered = Some(cid);
                        rx
                    });
                    send(&Frame::Control(if welcome && !allowed {
                        Control::Error { code: ErrorCode::Refused, message: "this socket serves the app and muyactl".into(), detail: None }
                    } else {
                        reply
                    }));
                    if !(welcome && allowed) {
                        return;
                    }
                    announced = muya_proto::hello_minor(hello);
                    out.minor.store(announced, std::sync::atomic::Ordering::Relaxed);
                    if let Control::Hello { role: r, .. } = hello {
                        role = Some(*r);
                    }
                    if let Some(rx) = events {
                        out.run_event_writer(rx);
                        self.kick();
                    }
                    continue;
                };
                let w = worker.get_or_insert_with(|| self.start_ordered(r, announced, out.clone()));
                // A connection that announced an older minor never gets a newer message (AC19 "later").
                if let Frame::Control(c) = &frame
                    && let Some(refusal) = muya_proto::needs_minor(c, announced)
                {
                    if w.send(Ordered::Reply(refusal)).is_err() {
                        return;
                    }
                    continue;
                }
                let item = match (r, frame) {
                    // Rpc replies carry their id, so calls start at once: a spawn waiting at the idle-replacement gate
                    // must not keep `ptyd.job_replaced` from being read on the same connection (§2.1).
                    (Role::App, Frame::Control(Control::Rpc { req, method, params })) => {
                        self.start_rpc(caller, req, method, params, &out, &cancels);
                        continue;
                    }
                    (Role::App, Frame::Control(Control::RpcCancel { req })) => {
                        if let Some(flag) = cancels.lock().unwrap().get(&req) {
                            flag.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        Ordered::Reply(Control::Ok)
                    }
                    (_, frame) => Ordered::Frame(frame),
                };
                if w.send(item).is_err() {
                    return;
                }
            }
        }
    }

    /// Requests with ordered replies run here, one at a time and in arrival order, as they did on the reader.
    fn start_ordered(self: &Arc<Self>, r: Role, announced: u16, out: Arc<ClientOut>) -> std::sync::mpsc::SyncSender<Ordered> {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Ordered>(256);
        let me = self.clone();
        let _ = std::thread::Builder::new().name("client-ordered".into()).spawn(move || {
            while let Ok(item) = rx.recv() {
                let reply = match item {
                    Ordered::Reply(c) => Some(c),
                    Ordered::Frame(f) => me.ordered(r, f, &out),
                };
                let reply = reply.map(|c| match c {
                    Control::Error { code: ErrorCode::Busy | ErrorCode::TooLarge, message, detail } if announced < muya_proto::MINOR_HANDOFF => {
                        Control::Error { code: ErrorCode::Internal, message, detail }
                    }
                    c => c,
                });
                if let Some(c) = reply
                    && !out.write(&Frame::Control(c).encode())
                {
                    return;
                }
            }
        });
        tx
    }

    fn ordered(self: &Arc<Self>, r: Role, frame: Frame, out: &Arc<ClientOut>) -> Option<Control> {
        match (r, frame) {
            (_, Frame::Control(Control::Upgrade)) if r != Role::App => Some(Control::Error {
                code: ErrorCode::BadRequest,
                message: "only the app restarts the sessions".into(),
                detail: None,
            }),
            (_, Frame::Control(Control::Upgrade)) => Some(self.upgrade()),
            (_, Frame::Control(Control::List)) => {
                // The list is how an app finds the terminals again after an update. muyad may have
                // come up before ptyd was listening (launchd starts both), served UNLINKED — no
                // sessions — and be waiting for something that needs ptyd before it links. Link
                // here, so the answer is ptyd's truth instead of an empty list the app would hold
                // on to for ever (operator after 5.0.9: "sessions did not load after the update";
                // quitting and reopening Muya was the only way back). Linking is idempotent and
                // fails fast when ptyd really is not there.

                // During a handoff the terminals are kept: answer them instead of waiting for the re-link (AC5).
                if !self.is_linked() && self.phase() == Phase::Normal {
                    let _ = self.probe_link();
                }
                Some(Control::Sessions { sessions: self.sessions() })
            }
            #[cfg(debug_assertions)]
            (_, Frame::Control(Control::Inspect { id })) => match (
                self.ask(id, |reply| Cmd::Modes { reply }),
                self.ask(id, |reply| Cmd::Fingerprint { reply }),
                self.ask(id, |reply| Cmd::Screen { reply }),
            ) {
                (Some(modes), Some(fingerprint), Some(screen)) => Some(Control::Inspected { modes, fingerprint, screen }),
                _ => Some(no_session()),
            },
            (Role::Muyactl, _) => Some(Control::Error { code: ErrorCode::BadRequest, message: "muyactl is read-only".into(), detail: None }),
            (_, Frame::Input { session, .. }) if self.refresh.holds(session) => None,
            (_, Frame::Input { session, data }) => {
                let bytes = data.len();
                self.notices.key(session, data.contains(&b'\r'));
                // Raw input has no reply; a refused frame is reported as an event to this client (P1.6 seam).
                if !self.send_input(session, data) {
                    let ev = serde_json::json!({ "session": session, "bytes": bytes, "limit": handoff::HELD_INPUT_MAX });
                    if let Ok(b) = Frame::Control(Control::Event { name: "input.busy".into(), payload: ev.to_string() }).try_encode() {
                        out.enqueue(&b);
                    }
                }
                None
            }
            (_, Frame::Control(c)) => Some(self.handle(c, out)),
            (_, Frame::Output { .. }) => Some(Control::Error { code: ErrorCode::BadRequest, message: "clients do not send output".into(), detail: None }),
        }
    }

    /// Runs an rpc call on its own thread and writes the `RpcReply` when it is done.
    fn start_rpc(
        self: &Arc<Self>,
        caller: rpc_bridge::Caller,
        req: u64,
        method: String,
        params: String,
        out: &Arc<ClientOut>,
        cancels: &Arc<Mutex<std::collections::HashMap<u64, Arc<std::sync::atomic::AtomicBool>>>>,
    ) {
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        cancels.lock().unwrap().insert(req, flag.clone());
        let (thread_out, cancels, handler) = (out.clone(), cancels.clone(), self.rpc.get().cloned());
        let spawned = std::thread::Builder::new().name("rpc".into()).spawn(move || {
            let outcome = match handler {
                Some(h) => h.call_as(caller, &method, &params, &flag),
                None => Err("this muyad serves no rpc calls".to_string()),
            };
            let was_cancelled = flag.load(std::sync::atomic::Ordering::Relaxed);
            cancels.lock().unwrap().remove(&req);
            let (ok, result) = match outcome {
                Ok(_) if was_cancelled && method == "sessions.search" => (true, serde_json::Value::Null.to_string()),
                Ok(v) => (true, v.to_string()),
                Err(e) => (false, e),
            };
            let (ok, result) = if result.len() > muya_proto::MAX_FRAME - 4096 {
                (false, "the answer is too large".to_string())
            } else {
                (ok, result)
            };
            thread_out.write(&Frame::Control(Control::RpcReply { req, ok, result }).encode());
        });
        if spawned.is_err() {
            out.write(&Frame::Control(Control::RpcReply { req, ok: false, result: "could not start the call".into() }).encode());
        }
    }

    fn handle(self: &Arc<Self>, c: Control, out: &Arc<ClientOut>) -> Control {
        match c {
            Control::Spawn { argv, cwd, env, cols, rows, .. } => match self.spawn(argv, cwd, env, cols, rows) {
                Ok((id, pid)) => Control::Spawned { id, pid },
                Err(e) => internal(e),
            },
            Control::Attach { id } => {
                let key = Arc::as_ptr(out) as usize;
                let out = out.clone();
                let sink: actor::Sink = Arc::new(move |f: &Frame| match f {
                    Frame::Control(c) if muya_proto::min_minor(c) > out.minor.load(std::sync::atomic::Ordering::Relaxed) => true,
                    f => out.write(&f.encode()),
                });
                // The actor sends Attached + snapshot itself, so no live frame can overtake them.
                match self.ask(id, |reply| Cmd::Subscribe { key, sink, reply }) {
                    Some(()) => Control::Ok,
                    None => no_session(),
                }
            }
            Control::Detach { id } => {
                let key = Arc::as_ptr(out) as usize;
                let out = out.clone();
                let sink: actor::Sink = Arc::new(move |f: &Frame| out.write(&f.encode()));
                match self.ask(id, |reply| Cmd::Detach { key, sink, reply }) {
                    Some(()) => Control::Ok,
                    None => no_session(),
                }
            }
            Control::Key { id, key, mods, text } => {
                self.notices.key(id, key == "enter" && mods == 0);
                self.encode_and_send(id, |reply| Cmd::Key { key, mods, text, reply })
            }
            Control::Paste { id, text } => {
                self.notices.key(id, false);
                self.encode_and_send(id, |reply| Cmd::Paste { text, reply })
            }
            Control::Mouse { id, col, row, button, action, mods } => {
                if self.refresh.holds(id) {
                    return Control::Ok;
                }
                // Counted only when the program gets it: most movements over a tab go nowhere.
                let Some(bytes) = self.ask(id, |reply| Cmd::Mouse { col, row, button, action, mods, reply }) else { return no_session() };
                if !bytes.is_empty() {
                    self.notices.key(id, false);
                }
                self.sent(self.send_input(id, bytes))
            }
            Control::Resize { id, cols, rows } => {
                let Some(tx) = self.actor(id) else { return no_session() };
                // Larger than any display; each new size is written to disk.
                let (cols, rows) = (cols.clamp(1, 2000), rows.clamp(1, 2000));
                let _ = tx.send(Cmd::Resize { cols, rows });
                if let Some(e) = self.sessions.lock().unwrap().get_mut(&id) {
                    (e.info.cols, e.info.rows) = (cols, rows);
                }
                self.request(Control::Resize { id, cols, rows }).unwrap_or_else(|e| internal(e))
            }
            Control::Close { id } => {
                let known = self.forget_closed(id);
                let reply = match self.request(Control::Close { id }) {
                    // An exited terminal muyad kept after ptyd was replaced is closed here alone.
                    Ok(Control::Error { code: ErrorCode::NoSuchSession, .. }) if known => Control::Ok,
                    Ok(c) => c,
                    Err(e) => internal(e),
                };
                self.kick();
                reply
            }
            _ => Control::Error { code: ErrorCode::BadRequest, message: "unexpected message".into(), detail: None },
        }
    }

    fn encode_and_send(&self, id: u64, make: impl FnOnce(Sender<Vec<u8>>) -> Cmd) -> Control {
        if self.refresh.holds(id) {
            return Control::Ok;
        }
        self.ask(id, make).map_or_else(no_session, |bytes| self.sent(self.send_input(id, bytes)))
    }

    fn sent(&self, taken: bool) -> Control {
        if taken {
            return Control::Ok;
        }
        Control::Error {
            code: ErrorCode::Busy,
            message: format!("not delivered: input held during the ptyd handoff is limited to {} bytes per session", handoff::HELD_INPUT_MAX),
            detail: None,
        }
    }
}

// ---- Live ptyd handoff and idle replacement (PRD update-keeps-sessions P1.5, D7, D15, D19, D23) ------------------

/// Counts a spawn as a live session while it is in flight, so the idle replacement never ends one being created.
struct GateTicket<'a>(&'a Muyad);

impl Drop for GateTicket<'_> {
    fn drop(&mut self) {
        let (g, cv) = &self.0.gate;
        g.lock().unwrap().in_flight -= 1;
        cv.notify_all();
    }
}

impl Muyad {
    pub fn phase(&self) -> Phase {
        *self.phase.lock().unwrap()
    }

    pub fn set_on_link_lost(&self, f: impl Fn(i32) + Send + Sync + 'static) {
        let _ = self.on_link_lost.set(Box::new(f));
    }

    /// The ptyd binary next to this muyad (D15); tests running muyad in-process name it.
    pub fn set_sibling_ptyd(&self, path: &std::path::Path) {
        *self.sibling_path.lock().unwrap() = Some(path.to_owned());
        *self.sibling_cache.lock().unwrap() = None;
    }

    pub fn set_handoff_policy(&self, p: handoff_policy::Policy) {
        *self.policy.lock().unwrap() = p;
    }

    #[cfg(feature = "test-hooks")]
    pub fn set_test_hooks(&self, h: TestHooks) {
        *self.hooks.lock().unwrap() = h;
    }

    fn hook_disable_park(&self) -> bool {
        #[cfg(feature = "test-hooks")]
        return self.hooks.lock().unwrap().disable_park;
        #[cfg(not(feature = "test-hooks"))]
        false
    }

    fn hook_no_self_stale(&self) -> bool {
        #[cfg(feature = "test-hooks")]
        return self.hooks.lock().unwrap().no_self_stale;
        #[cfg(not(feature = "test-hooks"))]
        false
    }

    fn hook_begin_skips_supervise(&self) -> bool {
        #[cfg(feature = "test-hooks")]
        return self.hooks.lock().unwrap().begin_skips_supervise;
        #[cfg(not(feature = "test-hooks"))]
        false
    }

    fn hook_begin_exit_delay(&self) -> Duration {
        #[cfg(feature = "test-hooks")]
        return self.hooks.lock().unwrap().begin_exit_delay;
        #[cfg(not(feature = "test-hooks"))]
        Duration::ZERO
    }

    fn hook_upgrade_begin_delay(&self) -> Duration {
        #[cfg(feature = "test-hooks")]
        return self.hooks.lock().unwrap().upgrade_begin_delay;
        #[cfg(not(feature = "test-hooks"))]
        Duration::ZERO
    }

    fn hook_disable_handoff(&self) -> bool {
        #[cfg(feature = "test-hooks")]
        return self.hooks.lock().unwrap().disable_handoff;
        #[cfg(not(feature = "test-hooks"))]
        false
    }

    /// `Handoff` frames this muyad has sent (AC48 counts them across restarts with the log line).
    pub fn handoffs_sent(&self) -> u64 {
        self.handoffs_sent.load(Ordering::SeqCst)
    }

    pub fn replace_jobs_sent(&self) -> u64 {
        self.replace_jobs_sent.load(Ordering::SeqCst)
    }

    /// The D19 latch key of the linked ptyd and the sibling; `None` without a link or sibling.
    pub fn handoff_pair(&self) -> Option<String> {
        let facts = self.ptyd_facts.lock().unwrap().clone()?;
        Some(self.sibling()?.pair(&facts))
    }

    pub fn ptyd_pid(&self) -> Option<i32> {
        self.ptyd_facts.lock().unwrap().as_ref().map(|f| f.pid)
    }

    fn kick(&self) {
        *self.kick.0.lock().unwrap() = true;
        self.kick.1.notify_all();
    }

    fn handoff_msg(&self, m: HandoffMsg) {
        match self.handoff_tx.lock().unwrap().as_ref() {
            Some(tx) => {
                let _ = tx.send(m);
            }
            None => eprintln!("muyad: unexpected handoff message from ptyd: {m:?}"),
        }
    }

    fn link_lost(&self, code: i32) {
        // D18: the next start judges exits against the moment the link ended, not against a later marker touch.
        if code != 0
            && let Some(r) = self.registry()
        {
            let at = match *self.link_end.lock().unwrap() {
                Some(registry::LinkEnd::Lost(t)) => t,
                _ => registry_now(),
            };
            r.record_teardown(at);
        }
        match self.on_link_lost.get() {
            Some(f) => f(code),
            None => {
                muya_core::credstore::finish_changes_before_exit();
                std::process::exit(code)
            }
        }
    }

    /// Only the established link's end counts; outside a handoff or replacement it ends this process as before.
    fn on_ptyd_eof(&self, generation: u64) {
        if generation != self.established_gen.load(Ordering::SeqCst) || generation != self.link_gen.load(Ordering::SeqCst) {
            return;
        }
        *self.to_ptyd.lock().unwrap() = None;
        self.folder_access.link_lost();
        eprintln!("muyad: ptyd connection closed");
        let phase = self.phase();
        *self.link_end.lock().unwrap() = Some(match phase {
            Phase::Replacing => registry::LinkEnd::Planned,
            _ => registry::LinkEnd::Lost(registry_now()),
        });
        match phase {
            Phase::Handoff => self.handoff_msg(HandoffMsg::Eof),
            Phase::Replacing => eprintln!("muyad: the idle ptyd exited for its replacement"),
            Phase::Normal if self.upgrading.load(Ordering::SeqCst) => self.link_lost(0),
            Phase::Normal => self.link_lost(2),
        }
    }

    fn latch(&self) -> Option<handoff::Latch> {
        self.state_dir.lock().unwrap().as_deref().map(handoff::Latch::in_dir)
    }

    fn sibling(&self) -> Option<handoff::Sibling> {
        let path = self.sibling_path.lock().unwrap().clone().or_else(handoff_policy::sibling_ptyd)?;
        let id = handoff::file_id(&path)?;
        let mut cache = self.sibling_cache.lock().unwrap();
        if let Some(c) = cache.as_ref().filter(|c| c.path == path && c.image == id) {
            return Some(c.clone());
        }
        *cache = handoff::Sibling::read(&path);
        cache.clone()
    }

    /// Sessions whose program still runs, plus spawns in flight and a running restore pass (§2.1: the idle exchange
    /// never overlaps a restore); exited ones never block a replacement (D18).
    fn live_count(&self) -> usize {
        let running = self.sessions.lock().unwrap().values().filter(|e| e.info.exited.is_none()).count();
        running + self.gate.0.lock().unwrap().in_flight + self.restore.lock().unwrap().busy()
    }

    fn app_ge14(&self) -> bool {
        self.app_minors.lock().unwrap().values().any(|m| *m >= muya_proto::MINOR_HANDOFF)
    }

    fn enter_gate(&self) -> io::Result<()> {
        let (g, cv) = &self.gate;
        let mut st = g.lock().unwrap();
        if st.closed {
            let mine = st.round;
            let end = Instant::now() + handoff::IDLE_GATE_WINDOW + Duration::from_secs(1);
            while st.closed && st.round == mine && Instant::now() < end {
                st = cv.wait_timeout(st, Duration::from_millis(100)).unwrap().0;
            }
            if st.timed_out_round == mine || (st.closed && st.round == mine) {
                return Err(unavailable("the ptyd replacement did not finish within 10 s"));
            }
        }
        st.in_flight += 1;
        Ok(())
    }

    fn open_gate(&self, timed_out: bool) {
        let (g, cv) = &self.gate;
        let mut st = g.lock().unwrap();
        st.closed = false;
        if timed_out {
            st.timed_out_round = st.round;
        }
        cv.notify_all();
    }

    fn defer(&self, reason: &'static str, detail: Option<String>) -> Option<&'static str> {
        let mut st = self.status.lock().unwrap();
        if st.deferred != Some(reason) {
            eprintln!("muyad: ptyd deferred ({reason}){}", detail.as_deref().map(|d| format!(": {d}")).unwrap_or_default());
        }
        st.deferred = Some(reason);
        if detail.is_some() {
            st.last_refused = detail;
        }
        Some(reason)
    }

    /// Re-evaluates the handoff trigger every 2 s and whenever sessions, apps or the link change.
    pub fn start_supervisor(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("ptyd-supervisor".into()).spawn(move || loop {
            {
                let Some(m) = weak.upgrade() else { return };
                let (flag, cv) = &m.kick;
                let mut k = flag.lock().unwrap();
                if !*k {
                    k = cv.wait_timeout(k, Duration::from_secs(2)).unwrap().0;
                }
                *k = false;
            }
            let Some(m) = weak.upgrade() else { return };
            m.evaluate();
        });
    }

    /// D26: the file at this process's launch path is not the image it runs (or either is unreadable).
    fn is_self_stale(&self) -> bool {
        if self.hook_no_self_stale() {
            return false;
        }
        let launched = std::env::current_exe().ok().and_then(|p| handoff::file_id(&p));
        let running = handoff::pid_path(std::process::id() as i32).and_then(|p| handoff::file_id(&p));
        launched.is_none() || launched != running
    }

    /// One pass of the D15 trigger: the outcome as a short word, for logs and tests.
    pub fn evaluate(self: &Arc<Self>) -> Option<&'static str> {
        let _one = self.supervise_lock.lock().unwrap();
        if self.upgrading.load(Ordering::SeqCst) || !self.is_linked() || self.phase() != Phase::Normal {
            return None;
        }
        if self.is_self_stale() {
            return Some("self_stale");
        }
        let facts = self.ptyd_facts.lock().unwrap().clone()?;
        let Some(sib) = self.sibling() else {
            self.status.lock().unwrap().deferred = None;
            return Some("no_sibling");
        };
        let current = sib.runs_in(&facts);
        let requested = self.replace_requested.swap(false, Ordering::SeqCst);
        let verdict = self.policy.lock().unwrap().verdict(&facts.build);
        self.status.lock().unwrap().replace_required = verdict == handoff_policy::WriterVerdict::MustReplace;
        if current && !requested {
            self.status.lock().unwrap().deferred = None;
            return Some("current");
        }
        let pair = sib.pair(&facts);
        let latch = self.latch();
        if self.live_count() == 0 && self.app_ge14() {
            let replaced = latch.as_ref().map(|l| l.state(&pair, "idle"));
            match replaced {
                Some(Ok(None)) => return self.idle_replace(&facts, &sib, &pair, if requested { "job_stale" } else { "idle" }),
                Some(Ok(Some(_))) => {}
                Some(Err(e)) => eprintln!("muyad: no idle replacement: {e}"),
                None => eprintln!("muyad: no idle replacement without a state dir"),
            }
        }
        if current {
            return Some("current");
        }
        if facts.minor < muya_proto::MINOR_HANDOFF {
            return self.defer("legacy", None);
        }
        if verdict != handoff_policy::WriterVerdict::Allowed {
            return self.defer("writer_denied", Some(format!("ptyd build {} is declined by this release's handoff policy", facts.build)));
        }
        if self.hook_disable_handoff() {
            return self.defer("disabled", None);
        }
        let Some(latch) = latch else { return Some("no_state_dir") };
        match latch.state(&pair, "handoff") {
            Err(e) => return self.defer("handoff_failed", Some(format!("attempt latch unreadable: {e}"))),
            Ok(Some(r)) if r.state == "refused" && !r.retry_due() => return self.defer("handoff_retrying", Some(r.detail)),
            Ok(Some(r)) if r.state != "ok" && r.state != "refused" => return self.defer("handoff_failed", (!r.detail.is_empty()).then_some(r.detail)),
            _ => {}
        }
        self.run_handoff(&facts, &sib, &pair, &latch)
    }

    /// D19 latch around the §2.1 exchange; every outcome but "re-linked to the sibling under the same pid" is `failed`.
    fn run_handoff(self: &Arc<Self>, facts: &handoff::PtydFacts, sib: &handoff::Sibling, pair: &str, latch: &handoff::Latch) -> Option<&'static str> {
        let _link = self.link_lock.lock().unwrap();
        let req = self.request_lock.lock().unwrap();
        if !self.is_linked() || self.ptyd_facts.lock().unwrap().as_ref() != Some(facts) {
            return None;
        }
        if let Err(e) = latch.record(pair, "handoff", "started", facts.pid, "") {
            return self.defer("handoff_failed", Some(format!("attempt latch not writable: {e}")));
        }
        let (tx, rx) = channel();
        *self.handoff_tx.lock().unwrap() = Some(tx);
        *self.phase.lock().unwrap() = Phase::Handoff;
        self.status.lock().unwrap().in_progress = Some("handoff");
        let exe = sib.path.to_string_lossy().into_owned();
        let cdhash = sib.cdhash.map(|h| muya_proto::hex(&h));
        let sent = {
            // Held from this write: ptyd stops reading its link at `Handoff`, so later input would die with the old image.
            let mut held = self.held.lock().unwrap();
            *held = Some(Held::default());
            self.write_ptyd(&Frame::Control(Control::Handoff { exe: exe.clone(), cdhash }).encode())
        };
        let outcome = match sent {
            Err(e) => Err((format!("Handoff not sent: {e}"), true, false)),
            Ok(()) => {
                self.handoffs_sent.fetch_add(1, Ordering::SeqCst);
                eprintln!("muyad: sending Handoff to {exe} (ptyd pid {}, pair {pair})", facts.pid);
                self.await_handoff(&rx, facts, sib, &req)
            }
        };
        *self.handoff_tx.lock().unwrap() = None;
        *self.phase.lock().unwrap() = Phase::Normal;
        self.status.lock().unwrap().in_progress = None;
        match outcome {
            Ok(()) => {
                if let Err(e) = latch.record(pair, "handoff", "ok", facts.pid, "") {
                    eprintln!("muyad: handoff succeeded but was not recorded: {e}");
                }
                self.release_held(true);
                let mut st = self.status.lock().unwrap();
                st.deferred = None;
                eprintln!("muyad: handoff done: ptyd pid {} runs {exe}", facts.pid);
                Some("handoff_ok")
            }
            Err((why, link_up, transient)) => {
                let recorded = if transient { latch.refuse(pair, facts.pid, &why) } else { latch.record(pair, "handoff", "failed", facts.pid, &why).map(|()| true) };
                // An unrecorded transient refusal counts as failed: retrying without a durable count could loop.
                let failed = recorded.unwrap_or_else(|e| {
                    eprintln!("muyad: handoff failure not recorded: {e}");
                    true
                });
                let reason = if failed { "handoff_failed" } else { "handoff_retrying" };
                eprintln!("muyad: handoff {}: {why}", if failed { "failed" } else { "refused, will retry" });
                let linked = self.is_linked();
                self.release_held(link_up && linked);
                self.defer(reason, Some(why));
                if !linked {
                    drop(req);
                    self.link_lost(2);
                }
                Some(reason)
            }
        }
    }

    /// `Err((why, the old link still serves, transient refusal before HandoffStarting))`.
    fn await_handoff(self: &Arc<Self>, rx: &Receiver<HandoffMsg>, facts: &handoff::PtydFacts, sib: &handoff::Sibling, req: &MutexGuard<'_, ()>) -> Result<(), (String, bool, bool)> {
        use muya_proto::HandoffRefusal::{Busy, ProbeFailed};
        match rx.recv_timeout(handoff::HANDOFF_REPLY_WINDOW) {
            Ok(HandoffMsg::Starting) => {}
            Ok(HandoffMsg::Refused(r, why)) => return Err((format!("refused: {why}"), true, matches!(r, ProbeFailed | Busy))),
            Ok(HandoffMsg::Eof) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err(("ptyd went away before answering".into(), false, false)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return Err((format!("no answer within {:?}", handoff::HANDOFF_REPLY_WINDOW), false, false)),
        }
        let deadline = Instant::now() + handoff::RELINK_WINDOW;
        loop {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(HandoffMsg::Eof) => break,
                Ok(HandoffMsg::Refused(_, why)) => return Err((format!("after starting: {why}"), true, false)),
                Ok(HandoffMsg::Starting) => {}
                Err(_) => return Err((format!("the old image neither exec'd nor failed within {:?}", handoff::RELINK_WINDOW), false, false)),
            }
        }
        while Instant::now() < deadline {
            match self.link_held(req) {
                Ok(()) => {
                    let now = self.ptyd_facts.lock().unwrap().clone();
                    return match now {
                        Some(f) if f.pid == facts.pid && sib.runs_in(&f) => Ok(()),
                        Some(f) => Err((format!("re-linked to pid {} running {:?}, not the sibling under pid {}", f.pid, f.path, facts.pid), true, false)),
                        None => Err(("re-linked to a ptyd whose pid is unreadable".into(), true, false)),
                    };
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::PermissionDenied) => return Err((format!("re-link refused: {e}"), false, false)),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        Err((format!("not re-linked within {:?}", handoff::RELINK_WINDOW), false, false))
    }

    /// §2.1 idle replacement (D7): ends nothing, so `Upgrade` serves 1.3 and 1.4 alike; the app re-registers the job.
    fn idle_replace(self: &Arc<Self>, facts: &handoff::PtydFacts, sib: &handoff::Sibling, pair: &str, reason: &'static str) -> Option<&'static str> {
        #[cfg(feature = "test-hooks")]
        {
            let pause = self.hooks.lock().unwrap().idle_gate_pause;
            if !pause.is_zero() {
                eprintln!("muyad: test hook: idle gate pause {} ms", pause.as_millis());
            }
            std::thread::sleep(pause);
        }
        {
            let mut g = self.gate.0.lock().unwrap();
            g.closed = true;
            g.round += 1;
        }
        if self.live_count() > 0 {
            self.open_gate(false);
            eprintln!("muyad: idle replacement abandoned: a session appeared");
            return Some("abandoned");
        }
        let Some(latch) = self.latch() else {
            self.open_gate(false);
            return None;
        };
        if let Err(e) = latch.record(pair, "idle", "started", facts.pid, reason) {
            self.open_gate(false);
            eprintln!("muyad: idle replacement not recorded, not started: {e}");
            return None;
        }
        let since = Instant::now();
        *self.phase.lock().unwrap() = Phase::Replacing;
        self.status.lock().unwrap().in_progress = Some("replace");
        self.replace_acked.store(false, Ordering::SeqCst);
        eprintln!("muyad: replacing idle ptyd pid {} ({reason})", facts.pid);
        let up = self.request_linked(Control::Upgrade);
        let ok = if matches!(up, Ok(Control::Upgrading { .. })) {
            self.replace_jobs_sent.fetch_add(1, Ordering::SeqCst);
            if let Err(e) = self.emit_event("ptyd.replace_job", &serde_json::json!({ "reason": reason })) {
                eprintln!("muyad: ptyd.replace_job not delivered: {e}");
            }
            let deadline = since + handoff::IDLE_GATE_WINDOW;
            let mut done = false;
            while Instant::now() < deadline {
                if !self.is_linked() {
                    let _ = self.ensure_link();
                }
                let on_sibling = self.is_linked() && self.ptyd_facts.lock().unwrap().as_ref().is_some_and(|f| sib.runs_in(f));
                if on_sibling && self.replace_acked.load(Ordering::SeqCst) {
                    done = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            done
        } else {
            eprintln!("muyad: ptyd did not accept Upgrade: {up:?}");
            false
        };
        *self.phase.lock().unwrap() = Phase::Normal;
        self.status.lock().unwrap().in_progress = None;
        let _ = latch.record(pair, "idle", if ok { "ok" } else { "failed" }, facts.pid, reason);
        self.open_gate(!ok);
        eprintln!("muyad: idle replacement {}", if ok { "done" } else { "did not finish within 10 s" });
        Some(if ok { "replaced" } else { "replace_timed_out" })
    }

    /// `ptyd.job_replaced`: the app re-registered the ptyd job.
    pub fn job_replaced(&self) -> Result<(), String> {
        if self.phase() != Phase::Replacing {
            return Err("no ptyd replacement is under way".into());
        }
        self.replace_acked.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// `ptyd.request_replace`: the app saw the ptyd job point outside its bundle; only with zero sessions.
    pub fn request_replace(&self) -> Result<bool, String> {
        if self.phase() != Phase::Normal {
            return Err("a ptyd exchange is already under way".into());
        }
        let started = self.is_linked() && self.live_count() == 0 && self.app_ge14();
        if started {
            self.replace_requested.store(true, Ordering::SeqCst);
            self.kick();
        }
        Ok(started)
    }

    /// `upgrade.begin` (§2.1, P1.7): park every terminal in ptyd and exit so launchd starts the new muyad.
    pub fn upgrade_begin(self: &Arc<Self>) -> Result<serde_json::Value, String> {
        let wait = self.hook_upgrade_begin_delay();
        if !wait.is_zero() {
            eprintln!("muyad: test hook: upgrade.begin waits {} ms", wait.as_millis());
            std::thread::sleep(wait);
        }
        self.planned_exit()
    }

    /// The one planned-exit path (D27): `upgrade.begin` and the installer's restart. Waits for a running handoff or idle
    /// exchange, parks, then exits after the reply; a second caller gets the first call's result.
    pub fn planned_exit(self: &Arc<Self>) -> Result<serde_json::Value, String> {
        let _one = (!self.hook_begin_skips_supervise()).then(|| self.supervise_lock.lock().unwrap());
        if let Some(done) = self.begin_result.lock().unwrap().clone() {
            return Ok(done);
        }
        if self.upgrading.load(Ordering::SeqCst) {
            return Err("an upgrade is already under way".into());
        }
        let live = self.sessions.lock().unwrap().values().filter(|e| e.info.exited.is_none()).count();
        let linked = self.is_linked() || (self.phase() == Phase::Normal && self.ensure_link().is_ok());
        let (mode, reason, parked) = if linked { ("live", None, self.park_all()) } else { ("restore", Some("ptyd_unavailable"), 0) };
        self.upgrading.store(true, Ordering::SeqCst);
        eprintln!("muyad: upgrade.begin: {mode}, {live} sessions, {parked} parked");
        let result = serde_json::json!({ "mode": mode, "sessions": live, "reason": reason, "parked": parked, "instance": self.instance });
        *self.begin_result.lock().unwrap() = Some(result.clone());
        let this = self.clone();
        std::thread::spawn(move || {
            muya_core::credstore::finish_changes_before_exit();
            std::thread::sleep(Duration::from_millis(200) + this.hook_begin_exit_delay()); // the reply goes out first
            if let Some(f) = this.on_upgrade.get() {
                f();
            }
        });
        Ok(result)
    }

    /// Hands each terminal's full VT snapshot to ptyd; a refused or oversized one falls back to the ring (D14).
    pub fn park_all(self: &Arc<Self>) -> usize {
        let minor = self.ptyd_facts.lock().unwrap().as_ref().map_or(0, |f| f.minor);
        if minor < muya_proto::MINOR_HANDOFF || self.hook_disable_park() {
            return 0;
        }
        let targets: Vec<(u64, String)> = self.sessions.lock().unwrap().iter().filter_map(|(id, e)| Some((*id, e.info.uuid.clone()?))).collect();
        let mut parked = 0;
        for (id, uuid) in targets {
            let Some(answer) = self.ask(id, |reply| Cmd::Park { reply }) else { continue };
            let Some((seq, snap)) = answer else {
                eprintln!("muyad: session {id}: on the alternate screen; not parked, the ring comes back");
                continue;
            };
            if snap.len() > muya_proto::PARK_MAX_BYTES {
                eprintln!("muyad: session {id}: snapshot of {} bytes is over the park bound; the ring alone comes back", snap.len());
                continue;
            }
            match self.request(Control::Park { uuid, seq, snapshot: muya_proto::b64_encode(&snap) }) {
                Ok(Control::Ok) => parked += 1,
                other => eprintln!("muyad: session {id}: not parked: {other:?}"),
            }
        }
        parked
    }
}

// ---- Session registry and stored output (PRD update-keeps-sessions P2.1, P2.4, D18) -------------------------------

/// The rpc caller class of a verified control-socket peer. The `Hello` role is self-declared, so only the verified
/// identity counts: an app identifier is the operator; muyactl, a kernel-cdhash peer or any other identity is not.
pub fn caller_for(peer: &muya_peer::Peer, operator_ids: &[&str]) -> rpc_bridge::Caller {
    match peer.trust {
        muya_peer::Trust::Signed if peer.identifier.as_deref().is_some_and(|id| operator_ids.contains(&id)) => rpc_bridge::Caller::Operator,
        // Unsigned dev build: nothing tells the app from another same-user process outside a Muya terminal (unchanged).
        // Only a debug or test-hooks build: a release build is always signed, so this never matches there, and if one
        // is ever unsigned a same-user process (an agent) must not become the operator (approve, vault reveal).
        #[cfg(any(debug_assertions, feature = "test-hooks"))]
        muya_peer::Trust::DevSameUser => rpc_bridge::Caller::Operator,
        #[cfg(not(any(debug_assertions, feature = "test-hooks")))]
        muya_peer::Trust::DevSameUser => rpc_bridge::Caller::Agent,
        muya_peer::Trust::Signed | muya_peer::Trust::KernelCdhash => rpc_bridge::Caller::Agent,
    }
}

/// The state dir holds resume facts and the dev scrollback key: a real directory of this user, narrowed to `0700`.
pub fn ensure_private_dir(dir: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let m = std::fs::symlink_metadata(dir)?;
    if !m.is_dir() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "not a directory (or a symlink)"));
    }
    if m.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("owned by uid {}", m.uid())));
    }
    if m.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn registry_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Keychain service of the scrollback key; the e2e variant has its own (D17).
#[cfg(not(feature = "e2e"))]
pub const SCROLLBACK_SERVICE: &str = muya_core::scrollback::KEYCHAIN_SERVICE;
#[cfg(feature = "e2e")]
pub const SCROLLBACK_SERVICE: &str = "com.staunch.muya.e2e.scrollback";

impl Muyad {
    pub fn registry(&self) -> Option<Arc<registry::Registry>> {
        self.registry.lock().unwrap().clone()
    }

    pub fn scrollback_hub(&self) -> Option<Arc<scrollback_host::Hub>> {
        self.scrollback.get().cloned()
    }

    pub fn last_reconciled(&self) -> Option<registry::Reconciled> {
        self.last_reconciled.lock().unwrap().clone()
    }

    fn hook_no_scrollback_key(&self) -> bool {
        #[cfg(feature = "test-hooks")]
        return self.hooks.lock().unwrap().no_scrollback_key;
        #[cfg(not(feature = "test-hooks"))]
        false
    }

    /// Call after the test hooks and before the first link; the key is fetched off the start path (D8), and builds
    /// without a Team ID use a state-dir key file, never the Keychain (AC43).
    pub fn start_persistence(self: &Arc<Self>) {
        let Some(dir) = self.state_dir.lock().unwrap().clone() else { return };
        let team = muya_peer::own_team();
        let source = muya_core::scrollback::select_key_source(team.as_deref(), muya_peer::own_dev_signed(), self.hook_no_scrollback_key(), &dir, SCROLLBACK_SERVICE);
        if self.scrollback.get().is_none() {
            self.gc_pending.store(true, Ordering::SeqCst);
        }
        let _ = self.scrollback.set(scrollback_host::Hub::start(&dir, source));
        let weak = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("liveness".into()).spawn(move || {
            loop {
                let Some(r) = weak.upgrade().and_then(|m| m.registry()) else { return };
                r.touch_liveness();
                drop(r);
                std::thread::sleep(registry::LIVENESS_EVERY);
            }
        });
    }

    /// `SIGTERM` (and a lost ptyd link): the reference point of the next start's restore rule (D18).
    pub fn record_teardown(&self) {
        if let Some(r) = self.registry() {
            r.record_teardown(registry_now());
        }
    }

    /// A ptyd below 1.4 (or in compat mode) never lists UUIDs: judging its sessions "not held" would restore running ones.
    fn ptyd_keeps_uuids(&self) -> bool {
        self.ptyd_facts.lock().unwrap().as_ref().is_some_and(|f| f.minor >= muya_proto::MINOR_HANDOFF)
    }

    fn reconcile_registry(&self, listed: &mut [SessionInfo]) {
        let Some(r) = self.registry() else { return };
        // P3.5 before the judgement: an adopted session is held, so its entry is never taken for a lost one.
        let taken: Vec<String> = listed.iter().filter_map(|s| s.uuid.clone()).collect();
        let unnamed: Vec<registry::Unnamed> = listed
            .iter()
            .filter(|s| s.uuid.is_none())
            .map(|s| registry::Unnamed {
                id: s.id,
                pid: s.pid,
                pid_started: if s.exited.is_some() { None } else { registry::pid_start_time(s.pid) },
                cwd: s.cwd.clone(),
                exited: s.exited.is_some(),
            })
            .collect();
        let mut named = r.adopt(&unnamed, &taken).into_iter();
        for s in listed.iter_mut().filter(|s| s.uuid.is_none()) {
            s.uuid = named.next().flatten();
        }
        if !self.ptyd_keeps_uuids() {
            return;
        }
        let held: Vec<registry::Held> = listed
            .iter()
            .filter_map(|s| Some(registry::Held { uuid: s.uuid.clone()?, id: s.id, pid: s.pid, cwd: s.cwd.clone(), exited: s.exited.is_some() }))
            .collect();
        let end = self.link_end.lock().unwrap().take();
        let rec = r.reconcile(&held, end);
        if !rec.pending.is_empty() {
            eprintln!("muyad: {} registry entries are pending restore (teardown {:?})", rec.pending.len(), rec.teardown);
        }
        self.judge_loss(&r, &rec, end);
        *self.last_reconciled.lock().unwrap() = Some(rec);
    }

    /// Under `request_lock`, before any actor of this link writes: a session ptyd holds keeps its file even when a failed
    /// write or an older registry copy left it out of the file (M1).
    fn gc_after_first_link(&self, listed: &[SessionInfo]) {
        if !self.gc_pending.swap(false, Ordering::SeqCst) {
            return;
        }
        let Some(dir) = self.state_dir.lock().unwrap().clone() else { return };
        let known = self.registry().and_then(|r| r.gc_known());
        let result = match known {
            None => {
                eprintln!("muyad: scrollback GC skipped: the session registry is unreadable, stale or was not loaded from disk");
                scrollback_host::Gc::Skipped
            }
            Some(mut known) => {
                known.extend(listed.iter().filter_map(|s| s.uuid.clone()));
                known.extend(self.sessions.lock().unwrap().values().filter_map(|e| e.info.uuid.clone()));
                scrollback_host::gc_orphans(&dir, &known)
            }
        };
        *self.gc_result.lock().unwrap() = Some(result);
    }

    /// What the scrollback GC of this process did; `None` until it ran.
    pub fn scrollback_gc(&self) -> Option<scrollback_host::Gc> {
        self.gc_result.lock().unwrap().clone()
    }

    /// The actor removes the file itself, so no write of its own queued earlier can recreate it.
    fn forget_closed(&self, id: u64) -> bool {
        let Some(e) = self.sessions.lock().unwrap().remove(&id) else { return false };
        if let Some(f) = self.status_files.lock().unwrap().remove(&id) {
            let _ = std::fs::remove_file(f);
        }
        let sent = e.tx.send(Cmd::Discard).is_ok();
        self.notices.forget(id);
        if let Some(uuid) = &e.info.uuid {
            if let Some(r) = self.registry() {
                r.remove(uuid);
            }
            if !sent && let Some(hub) = self.scrollback.get() {
                hub.discard(uuid);
            }
        }
        true
    }

    fn drop_persisted(&self, uuid: &str) {
        if let Some(r) = self.registry() {
            r.remove(uuid);
        }
        if let Some(hub) = self.scrollback.get() {
            hub.discard(uuid);
        }
    }

    /// `sessions.annotate` (D22): app-supplied resume facts, allow-listed; never environment values.
    pub fn annotate(&self, a: &registry::Annotate) -> Result<serde_json::Value, String> {
        let r = self.registry().ok_or("NoSuchSession: this muyad keeps no registry")?;
        let hub = self.scrollback_hub();
        if let Some(h) = &hub {
            h.wait_key(muya_core::scrollback::KEY_WAIT);
        }
        r.annotate(a, |facts| hub.as_ref().and_then(|h| h.facts_mac(facts))).map(|()| serde_json::json!({ "ok": true }))
    }

    /// `sessions.registry`. Without a registry it reads as unreadable and unlinked, so the app never migrates against it.
    pub fn registry_wire(&self) -> serde_json::Value {
        let unadopted = self.sessions.lock().unwrap().values().filter(|e| e.info.uuid.is_none() && e.info.exited.is_none()).count();
        let link = self.established_gen.load(Ordering::SeqCst);
        let linked = self.is_linked() && self.phase() == Phase::Normal && link != 0 && self.adopted_gen.load(Ordering::SeqCst) == link;
        match self.registry() {
            Some(r) => {
                let mut wire = r.wire_with(linked, unadopted);
                // The app carries a restored tab's mode into its next annotate, which signs it: a mode written to the file by
                // anything else must not get a signature that way.
                let hub = self.scrollback_hub();
                for e in r.entries().iter().filter(|e| e.kind != registry::Kind::Shell && restore::facts_authentic(hub.as_deref(), e)) {
                    if let Some(row) = wire["sessions"].as_array_mut().and_then(|s| s.iter_mut().find(|s| s["uuid"] == *e.uuid)) {
                        row["verified"] = true.into();
                        row["permission_mode"] = e.permission_mode.clone().into();
                    }
                }
                wire
            }
            None => serde_json::json!({ "schema": registry::SCHEMA, "sessions": [], "unreadable": true, "stale": false, "ptyd_linked": false, "unadopted": unadopted }),
        }
    }
}

// ---- Version skew: "restart sessions now / later" (PRD AC19, R7) -------------------------------

impl Muyad {
    /// Where the resume plan survives the restart (a private folder; the file holds folders and ids).
    /// The private state directory, only once `set_state_dir` accepted it.
    pub fn state_dir(&self) -> Option<std::path::PathBuf> {
        self.state_dir.lock().unwrap().clone()
    }

    pub fn gateway(&self) -> Option<&Arc<muya_core::gateway::downstream::Gateway>> {
        self.gateway.get()
    }

    pub fn start_gateway(self: &Arc<Self>, vault: &Arc<muya_core::credstore::CredStore>) {
        let (Some(dir), Some(home)) = (self.state_dir(), std::env::var_os("HOME")) else { return };
        let weak = Arc::downgrade(self);
        let emit = Arc::new(move |event: &str, payload: serde_json::Value| {
            let Some(app) = weak.upgrade() else { return };
            let _ = app.emit_event(event, &payload);
            // The session that asked hears what it hears after a click.
            if event == "muya://gateway-rule-approved" {
                let name = payload["server"].as_str().unwrap_or_default().to_string();
                std::thread::spawn(move || {
                    if let Some((by, at)) = app.gateway().and_then(|g| g.asked_by_approved(&name)) {
                        app.tell_decision(muya_core::background::notice::Kind::Server, &name, &by, at, true);
                    }
                });
            }
        });
        match muya_core::gateway::downstream::Gateway::open_with_events(&dir, std::path::Path::new(&home), emit) {
            Ok(gateway) => { gateway.attach_vault(vault); let _ = self.gateway.set(gateway); }
            Err(_) => eprintln!("muyad: downstream gateway configuration could not be opened"),
        }
    }

    pub fn set_state_dir(&self, dir: &std::path::Path) {
        if let Err(e) = ensure_private_dir(dir) {
            eprintln!("muyad: state dir {} refused ({e}): no registry, stored output or resume plan", dir.display());
            return;
        }
        *self.state_dir.lock().unwrap() = Some(dir.to_owned());
        // Loaded before the first link and before the liveness toucher runs: the marker's mtime is the old teardown.
        *self.registry.lock().unwrap() = Some(Arc::new(registry::Registry::load(dir)));
        // D19: an attempt still `started` means the muyad that made it died during it.
        let latch = handoff::Latch::in_dir(dir);
        match latch.fail_started() {
            Ok(0) => {}
            Ok(n) => {
                self.handoff_failed_at_start.store(true, Ordering::SeqCst);
                eprintln!("muyad: {n} handoff attempt(s) of a previous muyad never finished: marked failed");
            }
            Err(e) => eprintln!("muyad: handoff attempts unreadable: {e}"),
        }
        if let Err(e) = latch.prune_deaths(registry_now()) {
            eprintln!("muyad: ptyd death times not pruned: {e}");
        }
    }

    /// Replaces how Claude session ids are found (once). Tests; the default asks `claude agents --json`.
    pub fn set_claude_ids(&self, f: impl Fn(&[SessionInfo]) -> BTreeMap<u64, (String, Option<String>)> + Send + Sync + 'static) {
        let _ = self.claude_ids.set(Box::new(f));
    }

    /// Installs what happens after an `Upgrade` once its reply is written (once).
    pub fn set_on_upgrade(&self, f: impl Fn() + Send + Sync + 'static) {
        let _ = self.on_upgrade.set(Box::new(f));
    }

    /// Every session with its folder and Claude conversation, as the version dialog lists them.
    pub fn live_sessions(&self) -> Vec<LiveSession> {
        let infos = self.sessions();
        let claude = match self.claude_ids.get() {
            Some(f) => f(&infos),
            None => default_claude_ids(&infos),
        };
        infos
            .into_iter()
            .map(|i| {
                let found = claude.get(&i.id);
                let cwd = if !i.cwd.is_empty() { i.cwd.clone() } else { found.and_then(|(_, c)| c.clone()).unwrap_or_default() };
                LiveSession { id: i.id, pid: i.pid, cwd, claude_session_id: found.map(|(id, _)| id.clone()), exited: i.exited }
            })
            .collect()
    }

    /// "Restart sessions now": keeps the resume plan, ends the sessions, tells ptyd to start over
    /// and (after the reply is written) hands over to `on_upgrade`. App only (checked by the caller).
    fn upgrade(self: &Arc<Self>) -> Control {
        use std::sync::atomic::Ordering::SeqCst;
        if self.upgrading.swap(true, SeqCst) {
            return Control::Error { code: ErrorCode::BadRequest, message: "an upgrade is already under way".into(), detail: None };
        }
        let plan: Vec<LiveSession> = self.live_sessions().into_iter().filter(|s| s.exited.is_none()).collect();
        if let Err(e) = self.write_resume_plan(&plan) {
            self.upgrading.store(false, SeqCst);
            return internal(e);
        }
        // The legacy restart ends every session and the app reopens them from the resume plan: an explicit Close for
        // the registry, or the durable restore would resume them a second time.
        let ended: Vec<String> = {
            let ids: Vec<u64> = plan.iter().map(|s| s.id).collect();
            self.sessions.lock().unwrap().iter().filter(|(id, _)| ids.contains(id)).filter_map(|(_, e)| e.info.uuid.clone()).collect()
        };
        for uuid in &ended {
            self.drop_persisted(uuid);
        }
        let ptyd_new_enough = self.ptyd_version.lock().unwrap().as_ref().is_some_and(|v| v.major == muya_proto::PROTO_MAJOR && v.minor >= muya_proto::MINOR_UPGRADE);
        let mut ptyd_restarting = false;
        if self.is_linked() && ptyd_new_enough {
            ptyd_restarting = matches!(self.request(Control::Upgrade), Ok(Control::Upgrading { .. }));
        }
        if !ptyd_restarting && self.is_linked() {
            // An older (or unreachable) ptyd cannot be told: end the sessions one by one; the app
            // restarts that ptyd through launchd.
            for s in &plan {
                let _ = self.request(Control::Close { id: s.id });
            }
        }
        let this = self.clone();
        std::thread::spawn(move || {
            muya_core::credstore::finish_changes_before_exit();
            std::thread::sleep(Duration::from_millis(200)); // the reply goes out first
            if let Some(f) = this.on_upgrade.get() {
                f();
            }
        });
        Control::Upgrading { plan, ptyd_restarting }
    }

    fn plan_path(&self) -> Option<std::path::PathBuf> {
        self.state_dir.lock().unwrap().as_ref().map(|d| d.join(RESUME_PLAN_FILE))
    }

    fn write_resume_plan(&self, plan: &[LiveSession]) -> io::Result<()> {
        let Some(path) = self.plan_path() else { return Ok(()) };
        let body = serde_json::json!({
            "from_build": self.build,
            "created_at_ms": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
            "sessions": plan,
        });
        // Private file, replaced atomically: a crash between the two halves of the restart never
        // leaves a half-written plan.
        let tmp = path.with_extension("json.tmp");
        {
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
            f.write_all(body.to_string().as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, &path)
    }

    /// The `upgrade.resume_plan` rpc: what the previous build was running when it was restarted.
    pub fn resume_plan(&self) -> serde_json::Value {
        let read = self.plan_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        match read {
            Some(mut v) => {
                v["pending"] = true.into();
                v
            }
            None => serde_json::json!({ "pending": false, "sessions": [] }),
        }
    }

    /// The `upgrade.resume_done` rpc: the app has respawned the sessions; forget the plan.
    pub fn resume_done(&self) -> io::Result<()> {
        match self.plan_path() {
            Some(p) => match std::fs::remove_file(p) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
            None => Ok(()),
        }
    }

    /// The `upgrade.status` rpc: is a restart needed, and what would it end.
    pub fn upgrade_status(&self) -> serde_json::Value {
        let st = self.status.lock().unwrap().clone();
        let ptyd = self.ptyd_version.lock().unwrap().clone();
        let incompat = self.ptyd_incompat.lock().unwrap().clone();
        serde_json::json!({
            "muyad": Version { major: muya_proto::PROTO_MAJOR, minor: muya_proto::PROTO_MINOR, build: self.build.clone() },
            "ptyd": ptyd,
            "ptyd_compat": incompat.is_some(),
            "ptyd_required": incompat.as_ref().map(|d| d.client.clone()),
            "restart_needed": incompat.is_some(),
            "instance": self.instance,
            "ptyd_unverified": self.ptyd_unverified(),
            "ptyd_deferred": st.deferred.is_some(),
            "ptyd_deferred_reason": st.deferred,
            "ptyd_replace_required": st.replace_required,
            "last_handoff_refused": st.last_refused,
            "handoff_failed": self.latch().is_some_and(|l| l.last_handoff_failed()),
            "handoff_in_progress": st.in_progress,
            "registry_unreadable": self.registry().is_some_and(|r| r.unreadable()),
            "registry_stale": self.registry().is_some_and(|r| r.stale()),
            "sessions": self.live_sessions(),
        })
    }
}

/// Finds the Claude conversation in each session: `claude agents --json` lists live conversations
/// with the pid of the `claude` process; a process belongs to the session whose leader is its
/// session id (`getsid`), however deep a shell started it.
fn default_claude_ids(infos: &[SessionInfo]) -> BTreeMap<u64, (String, Option<String>)> {
    let mut out = BTreeMap::new();
    let Ok(agents) = muya_core::agents::list_agent_sessions_fresh(None) else { return out };
    for a in agents {
        if a.agent != "claude" || a.id.is_empty() || a.parent_id.is_some() {
            continue;
        }
        let Some(pid) = a.pid.and_then(|p| i32::try_from(p).ok()) else { continue };
        let sid = unsafe { libc::getsid(pid) };
        if sid <= 0 {
            continue;
        }
        if let Some(info) = infos.iter().find(|i| i.pid == sid) {
            let cwd = (!a.worktree.is_empty()).then(|| a.worktree.clone());
            out.entry(info.id).or_insert((a.id.clone(), cwd));
        }
    }
    out
}

fn no_session() -> Control {
    Control::Error { code: ErrorCode::NoSuchSession, message: "no such session".into(), detail: None }
}

fn internal(e: io::Error) -> Control {
    let code = if is_ptyd_unavailable(&e) { ErrorCode::NotApproved } else { ErrorCode::Internal };
    Control::Error { code, message: e.to_string(), detail: None }
}

/// Demultiplexes ptyd's stream: output to actors, Attached headers handled here (so the ring
/// that follows is recognised in order), handoff answers to the handoff, other control messages to the waiting requester.
fn read_ptyd(mut stream: UnixStream, me: std::sync::Weak<Muyad>, replies: Sender<Control>, generation: u64) {
    let mut dec = Decoder::default();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) | Err(_) => {
                if let Some(m) = me.upgrade() {
                    m.on_ptyd_eof(generation);
                }
                return;
            }
            Ok(n) => n,
        };
        dec.push(&buf[..n]);
        while let Ok(Some(frame)) = dec.next_frame() {
            let Some(me) = me.upgrade() else { return };
            match frame {
                Frame::Output { session, seq, mut data } => {
                    let mut sessions = me.sessions.lock().unwrap();
                    let Some(e) = sessions.get_mut(&session) else { continue };
                    let end = seq + data.len() as u64;
                    // After a re-link the ring repeats what this terminal already has: apply only what lies beyond it.
                    if end <= e.applied {
                        continue;
                    }
                    let seq = if seq < e.applied {
                        data.drain(..((e.applied - seq) as usize).min(data.len()));
                        e.applied
                    } else {
                        seq
                    };
                    e.applied = end;
                    let _ = e.tx.send(Cmd::Output { seq, data });
                    me.notices.screen(session);
                    e.info.end_seq = end;
                    if let Some((ring_end, _)) = &e.replay
                        && end >= *ring_end
                    {
                        let (_, modes) = e.replay.take().unwrap();
                        finish_replay(&me, session, &e.tx, modes);
                    }
                }
                Frame::Control(Control::Attached { id, start_seq, end_seq, modes }) => {
                    if let Some(e) = me.sessions.lock().unwrap().get_mut(&id) {
                        if std::mem::take(&mut e.kept) {
                            if start_seq > e.applied {
                                eprintln!("muyad: session {id}: ring starts at {start_seq}, after {}: output in between is lost", e.applied);
                            }
                        } else {
                            // D14: a parked snapshot is used only when the ring continues it without a gap.
                            if let Some((seq, snap)) = e.park.take() {
                                if start_seq <= seq && seq <= end_seq {
                                    let _ = e.tx.send(Cmd::Restore { seq, data: snap });
                                    e.applied = seq;
                                } else {
                                    eprintln!("muyad: session {id}: parked snapshot at {seq} does not meet the ring {start_seq}..{end_seq}; ring only");
                                }
                            }
                            if e.applied >= end_seq || start_seq == end_seq {
                                finish_replay(&me, id, &e.tx, modes.clone());
                            } else {
                                e.replay = Some((end_seq, modes.clone()));
                            }
                        }
                    }
                    let _ = replies.send(Control::Attached { id, start_seq, end_seq, modes });
                }
                Frame::Control(Control::Exited { id, status }) => {
                    let mut exited_uuid = None;
                    if let Some(e) = me.sessions.lock().unwrap().get_mut(&id)
                        && e.info.exited.is_none()
                    {
                        e.info.exited = Some(status);
                        let _ = e.tx.send(Cmd::Exited(status));
                        exited_uuid = e.info.uuid.clone();
                    }
                    // Outside the sessions lock: the registry write fsyncs.
                    if let (Some(uuid), Some(r)) = (exited_uuid, me.registry()) {
                        r.on_exit(&uuid, registry_now());
                    }
                    me.kick();
                }
                // An unsolicited event like `Exited`: it must never reach `replies`, where it would answer a later request.
                Frame::Control(Control::FolderProbeResult { folder, status, bundle_id }) => {
                    me.folder_access.deliver(&folder, status, bundle_id);
                }
                Frame::Control(Control::HandoffStarting { sessions, schema }) => {
                    eprintln!("muyad: ptyd hands off {sessions} sessions (schema {schema})");
                    me.handoff_msg(HandoffMsg::Starting);
                }
                Frame::Control(Control::HandoffRefused { reason, detail }) => {
                    me.handoff_msg(HandoffMsg::Refused(reason, format!("{reason:?}: {detail}")));
                }
                Frame::Control(c) => {
                    let _ = replies.send(c);
                }
                Frame::Input { .. } => {}
            }
        }
    }
}

/// After the ring: apply tracked modes, then (off this thread: it waits for a reply this thread
/// delivers) ask ptyd for a repaint.
fn finish_replay(me: &Arc<Muyad>, id: u64, tx: &Sender<Cmd>, modes: String) {
    let _ = tx.send(Cmd::Replayed { modes });
    let me = me.clone();
    std::thread::spawn(move || {
        let _ = me.request(Control::Resync { id });
    });
}

/// The command and environment a session runs with: the user's login shell when no argv is
/// given, a clean environment (no CLAUDE* markers; ptyd strips them too), LANG from the user's
/// locale like Terminal.app (Faz 0 S5: the agent environment has none).
pub fn session_command(argv: Vec<String>, env: Vec<(String, String)>) -> (Vec<String>, Vec<(String, String)>) {
    let shell = login_shell();
    let argv = if argv.is_empty() { vec![shell.clone(), "-l".into()] } else { argv };
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for k in ["HOME", "USER", "LOGNAME", "TMPDIR"] {
        if let Ok(v) = std::env::var(k) {
            out.insert(k.into(), v);
        }
    }
    out.insert("SHELL".into(), shell);
    out.insert("PATH".into(), "/usr/bin:/bin:/usr/sbin:/sbin".into());
    out.insert("TERM".into(), "xterm-256color".into());
    out.insert("COLORTERM".into(), "truecolor".into());
    out.insert("TERM_PROGRAM".into(), "Muya".into());
    out.insert("LANG".into(), locale_lang());
    for (k, v) in env {
        out.insert(k, v);
    }
    out.retain(|k, _| !k.starts_with("CLAUDE"));
    (argv, out.into_iter().collect())
}

fn login_shell() -> String {
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() && !(*pw).pw_shell.is_null() {
            return std::ffi::CStr::from_ptr((*pw).pw_shell).to_string_lossy().into_owned();
        }
    }
    "/bin/zsh".into()
}

/// `<AppleLocale>.UTF-8` when the system has that locale, else `en_US.UTF-8`.
pub fn locale_lang() -> String {
    let id = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLocale"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().split('@').next().unwrap_or("").to_owned())
        .unwrap_or_default();
    let candidate = format!("{id}.UTF-8");
    if !id.is_empty() && std::path::Path::new("/usr/share/locale").join(&candidate).exists() {
        candidate
    } else {
        "en_US.UTF-8".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_env_is_clean_and_has_a_real_locale() {
        let (argv, env) = session_command(vec![], vec![("CLAUDECODE".into(), "1".into()), ("FOO".into(), "bar".into())]);
        assert_eq!(argv.last().map(String::as_str), Some("-l"));
        let get = |k: &str| env.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
        assert_eq!(get("CLAUDECODE"), None);
        assert_eq!(get("FOO").as_deref(), Some("bar"));
        assert_eq!(get("TERM").as_deref(), Some("xterm-256color"));
        let lang = get("LANG").unwrap();
        assert!(std::path::Path::new("/usr/share/locale").join(&lang).exists(), "{lang}");
    }

    /// D27: `upgrading` must not turn a handoff's own EOF into a muyad exit (F1).
    #[test]
    fn eof_during_handoff_with_upgrading_set_goes_to_the_handoff() {
        let m = Muyad::offline(std::path::Path::new("/nonexistent/ptyd.sock"), "t");
        let lost = Arc::new(Mutex::new(Vec::new()));
        let l = lost.clone();
        m.set_on_link_lost(move |c| l.lock().unwrap().push(c));
        let (tx, rx) = channel();
        *m.handoff_tx.lock().unwrap() = Some(tx);
        *m.phase.lock().unwrap() = Phase::Handoff;
        m.upgrading.store(true, Ordering::SeqCst);
        m.on_ptyd_eof(0);
        assert!(matches!(rx.try_recv(), Ok(HandoffMsg::Eof)));
        assert!(lost.lock().unwrap().is_empty());
        *m.phase.lock().unwrap() = Phase::Normal;
        m.on_ptyd_eof(0);
        assert_eq!(*lost.lock().unwrap(), vec![0]);
    }
}

/// How many events may wait for one slow app client before it is dropped.
const EVENT_QUEUE: usize = 256;

/// One client connection's write side. Every write goes through here so that a failure (a timeout after a
/// half-written frame included) shuts the socket down: a framed stream that lost part of a frame can never
/// be used again, and the reader then ends the connection.
pub(crate) struct ClientOut {
    stream: Mutex<UnixStream>,
    dead: std::sync::atomic::AtomicBool,
    events: Mutex<Option<std::sync::mpsc::SyncSender<Vec<u8>>>>,
    /// What this connection announced: it gets no newer message.
    minor: std::sync::atomic::AtomicU16,
}

impl ClientOut {
    fn new(stream: UnixStream) -> Arc<Self> {
        Arc::new(ClientOut { stream: Mutex::new(stream), dead: Default::default(), events: Mutex::new(None), minor: Default::default() })
    }

    /// Writes one whole frame; `false` (and the connection shut down) when that failed or already had.
    fn write(&self, bytes: &[u8]) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if self.dead.load(Relaxed) {
            return false;
        }
        let mut s = self.stream.lock().unwrap();
        if s.write_all(bytes).is_ok() {
            return true;
        }
        self.dead.store(true, Relaxed);
        let _ = s.shutdown(std::net::Shutdown::Both);
        false
    }

    fn kill(&self) {
        self.dead.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = self.stream.lock().unwrap_or_else(|e| e.into_inner()).shutdown(std::net::Shutdown::Both);
    }

    /// Events leave through their own thread and a bounded queue, so a client that stops reading delays only itself.
    #[cfg(test)]
    fn start_event_writer(self: &Arc<Self>) {
        let rx = self.open_events();
        self.run_event_writer(rx);
    }

    /// Events queue from here; nothing is written until [`Self::run_event_writer`].
    fn open_events(&self) -> std::sync::mpsc::Receiver<Vec<u8>> {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(EVENT_QUEUE);
        *self.events.lock().unwrap() = Some(tx);
        rx
    }

    fn run_event_writer(self: &Arc<Self>, rx: std::sync::mpsc::Receiver<Vec<u8>>) {
        let me = Arc::downgrade(self);
        let _ = std::thread::Builder::new().name("client-events".into()).spawn(move || {
            while let Ok(bytes) = rx.recv() {
                let Some(out) = me.upgrade() else { return };
                if !out.write(&bytes) {
                    return;
                }
            }
        });
    }

    /// Queues an event; `false` when the client is gone or fell `EVENT_QUEUE` events behind (it is dropped then).
    fn enqueue(&self, bytes: &[u8]) -> bool {
        let guard = self.events.lock().unwrap();
        let Some(tx) = guard.as_ref() else { return false };
        match tx.try_send(bytes.to_vec()) {
            Ok(()) => true,
            Err(_) => {
                drop(guard);
                self.kill();
                false
            }
        }
    }
}

/// Sends `bytes` to every app client without holding the client list while writing; the clients that failed are forgotten.
fn fan_out(apps: &Mutex<Vec<(u64, Arc<ClientOut>)>>, bytes: &[u8]) -> Result<(), String> {
    let snapshot: Vec<(u64, Arc<ClientOut>)> = apps.lock().unwrap().clone();
    let gone: Vec<u64> = snapshot.iter().filter(|(_, out)| !out.enqueue(bytes)).map(|(id, _)| *id).collect();
    let mut apps = apps.lock().unwrap();
    if !gone.is_empty() {
        apps.retain(|(id, _)| !gone.contains(id));
    }
    if apps.is_empty() { Err("no app attached".into()) } else { Ok(()) }
}

#[cfg(test)]
mod client_out_tests {
    use super::*;
    use std::io::Read;
    use std::time::{Duration, Instant};

    fn client() -> (Arc<ClientOut>, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        a.set_write_timeout(Some(Duration::from_millis(100))).unwrap();
        let out = ClientOut::new(a);
        out.start_event_writer();
        (out, b)
    }

    #[test]
    fn a_failed_write_shuts_the_connection_down() {
        let (a, mut b) = UnixStream::pair().unwrap();
        a.set_write_timeout(Some(Duration::from_millis(50))).unwrap();
        let out = ClientOut::new(a);
        // The peer never reads: the kernel buffer fills, the write times out half-way.
        let big = vec![7u8; 8 << 20];
        assert!(!out.write(&big));
        assert!(!out.write(b"x"), "a dead connection takes no more frames");
        // The peer sees the stream end instead of the start of a new frame behind a torn one.
        b.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut sink = vec![0u8; 1 << 16];
        let mut ended = false;
        for _ in 0..1000 {
            match b.read(&mut sink) {
                Ok(0) | Err(_) => {
                    ended = true;
                    break;
                }
                Ok(_) => {}
            }
        }
        assert!(ended);
    }

    #[test]
    fn a_slow_app_client_does_not_stall_the_others() {
        let (slow, _slow_peer_never_reads) = client();
        let (fast, mut fast_peer) = client();
        let apps = Mutex::new(vec![(1u64, slow.clone()), (2u64, fast.clone())]);
        let event = vec![1u8; 64 * 1024];
        let t = Instant::now();
        // More than the slow client's socket buffer can hold (events are paced like real ones, so the queue never fills for the fast one).
        let reader = std::thread::spawn(move || {
            let mut got = 0usize;
            let mut buf = vec![0u8; 1 << 16];
            fast_peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            while got < 200 * 64 * 1024 {
                match fast_peer.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => got += n,
                }
            }
            got
        });
        for _ in 0..200 {
            std::thread::sleep(Duration::from_millis(2));
            assert!(fan_out(&apps, &event).is_ok());
        }
        let got = reader.join().unwrap();
        assert_eq!(got, 200 * 64 * 1024, "the fast client got every event");
        assert!(t.elapsed() < Duration::from_secs(4), "emitting took {:?}", t.elapsed());
        let ids: Vec<u64> = apps.lock().unwrap().iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, vec![2], "only the slow client was dropped");
    }
}

/// The last `max` lines of a screen: right-trimmed, with the empty rows under the last output dropped.
pub fn tail_lines(lines: Vec<String>, max: usize) -> Vec<String> {
    let mut v: Vec<String> = lines.into_iter().map(|l| l.trim_end().to_string()).collect();
    while v.last().is_some_and(|l| l.is_empty()) {
        v.pop();
    }
    let skip = v.len().saturating_sub(max);
    v.split_off(skip)
}

#[cfg(test)]
mod tail_tests {
    use super::tail_lines;
    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }
    #[test]
    fn drops_empty_rows_below_the_output_and_keeps_the_last_n() {
        assert_eq!(tail_lines(s(&["a  ", "b", "", "  ", ""]), 20), s(&["a", "b"]));
        assert_eq!(tail_lines(s(&["1", "2", "3", "4"]), 2), s(&["3", "4"]));
        assert_eq!(tail_lines(s(&["", ""]), 5), Vec::<String>::new());
        assert_eq!(tail_lines(s(&["x", "", "y"]), 5), s(&["x", "", "y"]), "blank rows between output stay");
    }
}

/// 128 random bits as hex; the OS source cannot fail on the supported systems, a zero id would only mean "unknown".
fn random_instance() -> String {
    let mut b = [0u8; 16];
    let _ = unsafe { libc::getentropy(b.as_mut_ptr().cast(), b.len()) };
    muya_proto::hex(&b)
}
