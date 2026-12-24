//! The resources inventory in muyad (PRD resources-inventory D1, D4, D10, D11, D27): one scan
//! thread owns the `muya_core::inventory` scanner and the cache file; the two Rpc methods only
//! read the served snapshot and set flags, so no Rpc worker ever waits on a scan.

use muya_core::inventory::model::{Item, SourceStatus, ToolStatus, Snapshot, Warning, VERSION};
use muya_core::inventory::scanner::{Config, ScanReport, Scanner};
use muya_core::inventory::tools::{CliRunner, ProcessRunner};
use serde::Serialize;
use serde_json::Value;
use std::io::Write;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const CACHE_FILE: &str = "resources-inventory.json";
pub const EVENT: &str = "resources.inventory_changed";
/// At most one automatic revalidation start per this time (PRD D4).
pub const FLOOR: Duration = Duration::from_secs(5);
/// A cache larger than this is treated as corrupt, never parsed.
const MAX_CACHE: u64 = 64 * 1024 * 1024;

pub type Emit = Arc<dyn Fn(u64) + Send + Sync>;
pub type RootsFn = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// Holds a scan at its start, so a test can observe the daemon while a scan is "slow".
#[cfg(any(test, feature = "test-hooks"))]
#[derive(Default)]
pub struct Gate {
    open: Mutex<bool>,
    cv: Condvar,
    entered: std::sync::atomic::AtomicUsize,
}

#[cfg(any(test, feature = "test-hooks"))]
impl Gate {
    pub fn closed() -> Arc<Gate> {
        Arc::new(Gate::default())
    }
    pub fn open(&self) {
        *self.open.lock().unwrap() = true;
        self.cv.notify_all();
    }
    /// Number of scans that reached the gate.
    pub fn entered(&self) -> usize {
        self.entered.load(Ordering::SeqCst)
    }
    fn pass(&self) {
        self.entered.fetch_add(1, Ordering::SeqCst);
        let mut o = self.open.lock().unwrap();
        while !*o {
            o = self.cv.wait(o).unwrap();
        }
    }
}

pub struct HostConfig {
    pub scanner: Config,
    pub runner: Arc<dyn CliRunner>,
    /// Where `resources-inventory.json` lives; `None` = no cache.
    pub state_dir: Option<PathBuf>,
    /// The app's `prefs.json` (key `resourcesInventory`).
    pub prefs: Option<PathBuf>,
    pub floor: Duration,
    pub roots: RootsFn,
    pub emit: Emit,
    #[cfg(any(test, feature = "test-hooks"))]
    pub gate: Option<Arc<Gate>>,
    /// Simulates a kill between the temp write and the rename of the cache.
    #[cfg(any(test, feature = "test-hooks"))]
    pub crash_before_rename: Arc<AtomicBool>,
}

impl HostConfig {
    pub fn new(scanner: Config, runner: Arc<dyn CliRunner>, state_dir: Option<PathBuf>, emit: Emit) -> HostConfig {
        HostConfig {
            scanner,
            runner,
            state_dir,
            prefs: None,
            floor: FLOOR,
            roots: Arc::new(|| muya_core::workspace_roots::load_workspace_roots().unwrap_or_default()),
            emit,
            #[cfg(any(test, feature = "test-hooks"))]
            gate: None,
            #[cfg(any(test, feature = "test-hooks"))]
            crash_before_rename: Arc::new(AtomicBool::new(false)),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Job {
    Refresh,
    Revalidate,
}

#[derive(Default)]
struct Ctl {
    served: Option<Arc<Snapshot>>,
    running: bool,
    /// A manual Refresh waits to run, or must run once more after the running scan (one follow-up).
    refresh_wanted: bool,
    /// An automatic revalidation waits for its turn (the floor).
    reval_wanted: bool,
    /// The change event of the last scan is being sent.
    notifying: bool,
    last_start: Option<Instant>,
    stop: bool,
    #[cfg(any(test, feature = "test-hooks"))]
    dbg: Dbg,
}

#[cfg(any(test, feature = "test-hooks"))]
#[derive(Default)]
struct Dbg {
    scans_started: usize,
    starts: Vec<Instant>,
    last_rescanned: Vec<(String, String)>,
}

struct Shared {
    ctl: Mutex<Ctl>,
    cv: Condvar,
    cfg_floor: Duration,
    prefs: Option<PathBuf>,
    roots: RootsFn,
    emit: Emit,
    /// Set by the observer in `Rpc::call_as` once `workspace.set_roots` succeeded (PRD §2.4).
    roots_known: AtomicBool,
}

/// What `resources.inventory` answers: the cached snapshot with the three live fields overridden.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Reply<'a> {
    version: u32,
    enabled: bool,
    state: &'a str,
    refreshing: bool,
    generation: u64,
    scanned_at: u64,
    roots: &'a [String],
    tools: &'a [ToolStatus],
    sources: &'a [SourceStatus],
    items: &'a [Item],
    warnings: &'a [Warning],
}

/// Only an explicit `"resourcesInventory": false` switches the inventory off (D11).
pub fn inventory_enabled(prefs: Option<&Path>) -> bool {
    let Some(p) = prefs else { return true };
    let Ok(bytes) = std::fs::read(p) else { return true };
    serde_json::from_slice::<Value>(&bytes).ok().and_then(|v| v.get("resourcesInventory").and_then(Value::as_bool)).unwrap_or(true)
}

pub struct InventoryHost {
    sh: Arc<Shared>,
}

impl Drop for InventoryHost {
    fn drop(&mut self) {
        self.sh.ctl.lock().unwrap().stop = true;
        self.sh.cv.notify_all();
    }
}

enum Loaded {
    Scanner(Box<Scanner>),
    /// No usable cache; `keep` = the file is of a newer version and must not be replaced.
    Fresh { keep: bool },
}

fn load_cache(cfg: &HostConfig, path: Option<&Path>) -> Loaded {
    let Some(path) = path else { return Loaded::Fresh { keep: false } };
    let Ok(meta) = std::fs::metadata(path) else { return Loaded::Fresh { keep: false } };
    if meta.len() > MAX_CACHE {
        return Loaded::Fresh { keep: false };
    }
    let Ok(body) = std::fs::read_to_string(path) else { return Loaded::Fresh { keep: false } };
    match Scanner::from_cache(cfg.scanner.clone(), cfg.runner.clone(), &body) {
        Ok(s) => Loaded::Scanner(Box::new(s)),
        // A cache written by a newer muyad is kept as it is; a corrupt or older one is replaced.
        Err(_) => Loaded::Fresh { keep: newer_version(&body) },
    }
}

fn newer_version(body: &str) -> bool {
    serde_json::from_str::<Value>(body).ok().and_then(|v| v.get("version").and_then(Value::as_u64)).is_some_and(|v| v > u64::from(VERSION))
}

fn write_cache(path: &Path, body: &str, crash: bool) -> std::io::Result<()> {
    let (tmp, mut f) = muya_core::scrollback::create_private_temp(path)?;
    let res = (|| {
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
        if crash {
            return Ok(false);
        }
        std::fs::rename(&tmp, path)?;
        Ok(true)
    })();
    match res {
        Ok(true) => Ok(()),
        // A simulated kill leaves the temp file behind, as a real one would.
        Ok(false) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

impl InventoryHost {
    /// The daemon's own configuration from its environment; `None` without a HOME.
    pub fn production(state_dir: Option<PathBuf>, prefs: Option<PathBuf>, emit: Emit) -> Option<Arc<InventoryHost>> {
        let scanner = Config::from_env()?;
        let runner: Arc<dyn CliRunner> = Arc::new(ProcessRunner { timeout: scanner.limits.cli_timeout });
        let mut cfg = HostConfig::new(scanner, runner, state_dir, emit);
        cfg.prefs = prefs;
        Some(Self::start(cfg))
    }

    pub fn start(cfg: HostConfig) -> Arc<InventoryHost> {
        let cache_path = cfg.state_dir.as_ref().map(|d| d.join(CACHE_FILE));
        if let Some(p) = &cache_path {
            muya_core::scrollback::sweep_temps(p);
        }
        let (scanner, keep) = match load_cache(&cfg, cache_path.as_deref()) {
            Loaded::Scanner(s) => (*s, false),
            Loaded::Fresh { keep } => (Scanner::new(cfg.scanner.clone(), cfg.runner.clone()), keep),
        };
        let served = scanner.snapshot().cloned().map(Arc::new);
        let sh = Arc::new(Shared {
            ctl: Mutex::new(Ctl { served, ..Ctl::default() }),
            cv: Condvar::new(),
            cfg_floor: cfg.floor,
            prefs: cfg.prefs.clone(),
            roots: cfg.roots.clone(),
            emit: cfg.emit.clone(),
            roots_known: AtomicBool::new(false),
        });
        let thread_sh = sh.clone();
        let writer = Writer {
            path: if keep { None } else { cache_path },
            #[cfg(any(test, feature = "test-hooks"))]
            crash: cfg.crash_before_rename.clone(),
        };
        #[cfg(any(test, feature = "test-hooks"))]
        let gate = cfg.gate.clone();
        let spawned = std::thread::Builder::new().name("muyad-inventory".into()).spawn(move || {
            scan_loop(thread_sh, scanner, writer, #[cfg(any(test, feature = "test-hooks"))] gate)
        });
        if spawned.is_err() {
            eprintln!("muyad: inventory scan thread not started");
        }
        Arc::new(InventoryHost { sh })
    }

    /// The observer of `workspace.set_roots`: from now on the roots list is the app's (PRD §2.4).
    pub fn roots_pushed(&self) {
        self.sh.roots_known.store(true, Ordering::SeqCst);
    }

    /// `resources.inventory` and `resources.inventory_refresh`; the caller has checked app-only.
    pub fn call(&self, method: &str) -> Result<Value, String> {
        match method {
            "resources.inventory" => Ok(self.inventory()),
            "resources.inventory_refresh" => self.refresh(),
            other => Err(format!("unknown method '{other}'")),
        }
    }

    /// Read the same typed snapshot used by the Resources page.
    pub fn discovery_snapshot(&self) -> Result<Arc<Snapshot>, String> {
        if !self.enabled() {
            return Err("Resources Inventory is disabled in Muya.".into());
        }
        let snapshot = self.sh.ctl.lock().unwrap().served.clone();
        self.request_revalidate();
        snapshot.ok_or_else(|| "Resources Inventory is scanning. Retry shortly.".into())
    }

    fn enabled(&self) -> bool {
        inventory_enabled(self.sh.prefs.as_deref())
    }

    fn inventory(&self) -> Value {
        if !self.enabled() {
            let r = Reply { version: VERSION, enabled: false, state: "never", refreshing: false, generation: 0, scanned_at: 0, roots: &[], tools: &[], sources: &[], items: &[], warnings: &[] };
            return serde_json::to_value(&r).unwrap_or(Value::Null);
        }
        let (served, busy, running) = {
            let c = self.sh.ctl.lock().unwrap();
            (c.served.clone(), c.running || c.refresh_wanted || c.reval_wanted, c.running)
        };
        // The reply is computed from what was served before this call asked for a revalidation.
        let value = match &served {
            Some(s) => {
                let r = Reply { version: VERSION, enabled: true, state: "ready", refreshing: running, generation: s.generation, scanned_at: s.scanned_at, roots: &s.roots, tools: &s.tools, sources: &s.sources, items: &s.items, warnings: &s.warnings };
                serde_json::to_value(&r)
            }
            None => {
                let state = if busy { "scanning" } else { "never" };
                let r = Reply { version: VERSION, enabled: true, state, refreshing: false, generation: 0, scanned_at: 0, roots: &[], tools: &[], sources: &[], items: &[], warnings: &[] };
                serde_json::to_value(&r)
            }
        };
        self.request_revalidate();
        value.unwrap_or(Value::Null)
    }

    fn request_revalidate(&self) {
        self.sh.ctl.lock().unwrap().reval_wanted = true;
        self.sh.cv.notify_all();
    }

    fn refresh(&self) -> Result<Value, String> {
        if !self.enabled() {
            return Err("Disabled: resources inventory is off".into());
        }
        let mut c = self.sh.ctl.lock().unwrap();
        let started = !c.running && !c.refresh_wanted;
        c.refresh_wanted = true;
        let generation = c.served.as_ref().map(|s| s.generation).unwrap_or(0);
        drop(c);
        self.sh.cv.notify_all();
        Ok(serde_json::json!({ "generation": generation, "started": started }))
    }
}

#[cfg(any(test, feature = "test-hooks"))]
pub struct Stats {
    pub scans_started: usize,
    pub starts: Vec<Instant>,
    pub last_rescanned: Vec<(String, String)>,
}

#[cfg(any(test, feature = "test-hooks"))]
impl InventoryHost {
    pub fn stats(&self) -> Stats {
        let c = self.sh.ctl.lock().unwrap();
        Stats { scans_started: c.dbg.scans_started, starts: c.dbg.starts.clone(), last_rescanned: c.dbg.last_rescanned.clone() }
    }

    /// Blocks until no scan runs and none is waiting (the floor included).
    pub fn wait_idle(&self, within: Duration) -> bool {
        let end = Instant::now() + within;
        let mut c = self.sh.ctl.lock().unwrap();
        while c.running || c.notifying || c.refresh_wanted || c.reval_wanted {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            c = self.sh.cv.wait_timeout(c, left.min(Duration::from_millis(20))).unwrap().0;
        }
        true
    }

    /// The cached snapshot's generation as served now (0 = none).
    pub fn served_generation(&self) -> u64 {
        self.sh.ctl.lock().unwrap().served.as_ref().map(|s| s.generation).unwrap_or(0)
    }
}

struct Writer {
    path: Option<PathBuf>,
    #[cfg(any(test, feature = "test-hooks"))]
    crash: Arc<AtomicBool>,
}

impl Writer {
    fn write(&self, body: &str) {
        let Some(path) = &self.path else { return };
        #[cfg(any(test, feature = "test-hooks"))]
        let crash = self.crash.load(Ordering::SeqCst);
        #[cfg(not(any(test, feature = "test-hooks")))]
        let crash = false;
        if let Err(e) = write_cache(path, body, crash) {
            eprintln!("muyad: inventory cache not written ({:?})", e.kind());
        }
    }
}

fn scan_loop(sh: Arc<Shared>, mut scanner: Scanner, writer: Writer, #[cfg(any(test, feature = "test-hooks"))] gate: Option<Arc<Gate>>) {
    loop {
        let job = {
            let mut c = sh.ctl.lock().unwrap();
            loop {
                if c.stop {
                    return;
                }
                if c.refresh_wanted {
                    c.refresh_wanted = false;
                    c.reval_wanted = false;
                    c.running = true;
                    break Job::Refresh;
                }
                if c.reval_wanted {
                    let now = Instant::now();
                    let due = c.last_start.map(|t| t + sh.cfg_floor).unwrap_or(now);
                    if now >= due {
                        c.reval_wanted = false;
                        c.running = true;
                        break Job::Revalidate;
                    }
                    c = sh.cv.wait_timeout(c, due - now).unwrap().0;
                    continue;
                }
                c = sh.cv.wait(c).unwrap();
            }
        };
        if !inventory_enabled(sh.prefs.as_deref()) {
            let mut c = sh.ctl.lock().unwrap();
            c.running = false;
            sh.cv.notify_all();
            continue;
        }
        {
            let mut c = sh.ctl.lock().unwrap();
            let now = Instant::now();
            c.last_start = Some(now);
            #[cfg(any(test, feature = "test-hooks"))]
            {
                c.dbg.scans_started += 1;
                c.dbg.starts.push(now);
            }
        }
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(g) = &gate {
            g.pass();
        }
        let roots = sh.roots_known.load(Ordering::SeqCst).then(|| (sh.roots)());
        let report = std::panic::catch_unwind(AssertUnwindSafe(|| match job {
            Job::Refresh => scanner.refresh(roots.as_deref()),
            Job::Revalidate => scanner.revalidate(roots.as_deref()),
        }));
        let report = report.unwrap_or_else(|_| {
            eprintln!("muyad: inventory scan failed");
            ScanReport::default()
        });
        let touched = !report.rescanned.is_empty() || report.changed;
        let served = touched.then(|| scanner.snapshot().cloned().map(Arc::new)).flatten();
        if touched {
            writer.write(&scanner.to_cache());
        }
        {
            let mut c = sh.ctl.lock().unwrap();
            if served.is_some() {
                c.served = served;
            }
            #[cfg(any(test, feature = "test-hooks"))]
            {
                c.dbg.last_rescanned = report.rescanned.clone();
            }
            c.running = false;
            c.notifying = report.changed;
            sh.cv.notify_all();
        }
        if report.changed {
            (sh.emit)(report.generation);
            sh.ctl.lock().unwrap().notifying = false;
            sh.cv.notify_all();
        }
    }
}
